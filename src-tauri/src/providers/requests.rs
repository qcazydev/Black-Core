use super::{field, JsonResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

const TOOL_NAME: &str = "propose_edit";
const DESCRIPTION: &str = "Предложить изменение одного текстового файла проекта для просмотра пользователем. Передай относительный путь и полное новое содержимое, при удалении пустую строку. Никаких изменений на диске этот вызов не выполняет.";

fn schema() -> Value {
    json!({
        "type":"object",
        "properties":{
            "path":{"type":"string","description":"Путь относительно корня проекта"},
            "content":{"type":"string","description":"Всё содержимое файла после изменения"},
            "delete":{"type":"boolean","description":"Запросить удаление файла"}
        },
        "required":["path","content","delete"], "additionalProperties":false
    })
}

fn tools(provider: &str) -> Value {
    let mut def = json!({"name":TOOL_NAME,"description":DESCRIPTION,"parameters":schema()});
    match provider {
        "anthropic" => {
            json!([{"name":TOOL_NAME,"description":DESCRIPTION,"input_schema":schema()}])
        }
        "gemini" => {
            def["parametersJsonSchema"] = def["parameters"].take();
            def.as_object_mut().unwrap().remove("parameters");
            json!([{"functionDeclarations":[def]}])
        }
        "openai" => {
            def["type"] = "function".into();
            def["strict"] = true.into();
            json!([def])
        }
        _ => json!([{"type":"function","function":def}]),
    }
}

fn image(url: &str) -> Result<(&str, &str), String> {
    let (mime, data) = url
        .strip_prefix("data:")
        .and_then(|v| v.split_once(";base64,"))
        .ok_or("Передайте изображение как локальное вложение.")?;
    if !matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) || data.is_empty()
        || data.len() > 28 * 1024 * 1024
        || STANDARD.decode(data).is_err()
    {
        return Err("Повреждённое, слишком большое или неподдерживаемое изображение.".into());
    }
    Ok((mime, data))
}

fn messages(data: &Value, provider: &str) -> Result<(String, Vec<Value>), String> {
    let source = data["messages"]
        .as_array()
        .ok_or("Нет сообщений для отправки.")?;
    let mut systems = Vec::new();
    let mut messages = Vec::new();
    let mut has_user = false;
    for msg in source {
        let role = field(msg, "role");
        let text = msg["content"]
            .as_str()
            .ok_or("Текст сообщения должен быть строкой.")?;
        let attachments = msg["images"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !attachments.is_empty() && role != "user" {
            return Err("Изображения разрешены только в сообщениях пользователя.".into());
        }
        match role {
            "system" => {
                systems.push(text);
                continue;
            }
            "user" => has_user = true,
            "assistant" => {}
            _ => return Err("Неизвестная роль в диалоге.".into()),
        }
        if text.is_empty() && attachments.is_empty() {
            continue;
        }
        let mut parts = Vec::new();
        if !text.is_empty() && provider != "ollama" {
            parts.push(match provider {
                "gemini" => json!({"text":text}),
                "openai" => json!({"type":if role == "assistant" { "output_text" } else { "input_text" }, "text":text}),
                _ => json!({"type":"text","text":text}),
            });
        }
        for item in attachments {
            let uri = item.as_str().ok_or("Неверное изображение.")?;
            let (mime, bytes) = image(uri)?;
            parts.push(match provider {
                "ollama" => json!(bytes),
                "anthropic" => json!({"type":"image","source":{"type":"base64","media_type":mime,"data":bytes}}),
                "gemini" => json!({"inlineData":{"mimeType":mime,"data":bytes}}),
                "openai" => json!({"type":"input_image","image_url":uri}),
                _ => json!({"type":"image_url","image_url":{"url":uri}}),
            });
        }
        let item = match provider {
            "gemini" => json!({"role":if role=="assistant" {"model"} else {"user"},"parts":parts}),
            "ollama" if !parts.is_empty() => json!({"role":role,"content":text,"images":parts}),
            "anthropic" => json!({"role":role,"content":parts}),
            _ if attachments.is_empty() => json!({"role":role,"content":text}),
            _ => json!({"role":role,"content":parts}),
        };
        messages.push(item);
    }
    if !has_user || messages.is_empty() {
        return Err("Добавьте сообщение пользователя.".into());
    }
    Ok((systems.join("\n\n"), messages))
}

pub(super) fn path(provider: &str, model: &str) -> Result<String, String> {
    if model.is_empty() || model.len() > 1024 || model.chars().any(char::is_control) {
        return Err("Выберите модель или укажите её идентификатор.".into());
    }
    Ok(match provider {
        "gemini" => {
            let id = model.trim_start_matches("models/");
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            {
                return Err("Укажите идентификатор модели Gemini.".into());
            }
            format!("/models/{id}:streamGenerateContent?alt=sse")
        }
        "anthropic" => "/messages".into(),
        "openai" => "/responses".into(),
        "ollama" => "/api/chat".into(),
        "opencode" => "/openai/v1/chat/completions".into(),
        _ => "/chat/completions".into(),
    })
}

fn number(data: &Value, name: &str, min: f64, max: f64) -> Result<Option<f64>, String> {
    if data[name].is_null() {
        return Ok(None);
    }
    data[name]
        .as_f64()
        .filter(|x| (min..=max).contains(x))
        .map(Some)
        .ok_or_else(|| format!("Параметр {name} вне диапазона {min}–{max}."))
}

pub(super) fn body(provider: &str, data: &Value) -> JsonResult {
    let model = field(data, "model");
    let reasoning = field(data, "reasoning");
    let (system, mut msgs) = messages(data, provider)?;
    let temperature = number(
        data,
        "temperature",
        0.,
        if provider == "anthropic" { 1. } else { 2. },
    )?;
    let top_p = number(data, "topP", 0., 1.)?;
    let max = data["maxTokens"].as_u64().filter(|n| *n > 0);
    let mut body = json!({"model":model,"stream":true});
    let mut params = json!({});
    if let Some(value) = temperature {
        params["temperature"] = value.into();
    }
    if let Some(value) = top_p {
        params[if provider == "gemini" {
            "topP"
        } else {
            "top_p"
        }] = value.into();
    }
    if let Some(value) = max {
        let key = match provider {
            "openai" => "max_output_tokens",
            "ollama" => "num_predict",
            "gemini" => "maxOutputTokens",
            _ => "max_tokens",
        };
        params[key] = value.into();
    }
    match provider {
        "gemini" => {
            body = json!({"contents":msgs});
            if !system.is_empty() {
                body["systemInstruction"] = json!({"parts":[{"text":system}]});
            }
            if !reasoning.is_empty() {
                params["thinkingConfig"] = json!({"thinkingLevel":reasoning.to_ascii_uppercase()});
            }
            body["generationConfig"] = params.take();
        }
        "anthropic" => {
            body["messages"] = msgs.into();
            if !system.is_empty() {
                body["system"] = system.into();
            }
            if max.is_none() {
                body["max_tokens"] = 4096.into();
            }
            if !reasoning.is_empty() {
                body["output_config"] = json!({"effort":reasoning});
            }
        }
        "openai" => {
            body["input"] = msgs.into();
            body["store"] = false.into();
            if !system.is_empty() {
                body["instructions"] = system.into();
            }
            if !reasoning.is_empty() {
                body["reasoning"] = json!({"effort":reasoning});
            }
        }
        _ => {
            if !system.is_empty() {
                msgs.insert(0, json!({"role":"system","content":system}));
            }
            body["messages"] = msgs.into();
            if provider == "ollama" {
                if let Some(n) = data["context"].as_u64().filter(|n| *n > 0) {
                    params["num_ctx"] = n.into();
                }
                if !reasoning.is_empty() {
                    body["think"] = match reasoning {
                        "true" | "on" => true.into(),
                        "false" | "off" | "none" => false.into(),
                        _ => reasoning.into(),
                    };
                }
                body["options"] = params.take();
            } else {
                if provider != "compatible" || data["includeUsage"] != false {
                    body["stream_options"] = json!({"include_usage":true});
                }
                if provider == "builtin" {
                    body["timings_per_token"] = true.into();
                }
                if !reasoning.is_empty() {
                    body["reasoning_effort"] = reasoning.into();
                }
            }
        }
    }
    if let Value::Object(options) = params {
        body.as_object_mut().unwrap().extend(options);
    }
    if data["tools"] == true {
        body["tools"] = tools(provider);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_remote_attachments() {
        let payload =
            json!({"messages":[{"role":"user","content":"x","images":["https://host/track"]}]});
        assert!(body("compatible", &payload).is_err());
        assert!(path("gemini", "../../other").is_err());
    }

    #[test]
    fn native_formats() {
        let input = json!({"messages":[{"role":"system","content":"rules"},{"role":"user","content":"hello"}],
            "model":"abc","topP":0.95,"context":1024,"tools":true,"maxTokens":12});
        assert_eq!(body("anthropic", &input).unwrap()["system"], "rules");
        assert_eq!(
            body("gemini", &input).unwrap()["generationConfig"]["maxOutputTokens"],
            12
        );
        assert_eq!(body("ollama", &input).unwrap()["options"]["num_ctx"], 1024);
        assert_eq!(
            body("opencode", &input).unwrap()["stream_options"]["include_usage"],
            true
        );
        assert_eq!(
            body("openai", &input).unwrap()["tools"][0]["name"],
            TOOL_NAME
        );
    }
}
