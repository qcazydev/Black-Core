use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn server(base: String, provider: &str, key: String) -> Server {
    crate::tls_init();
    Server {
        provider: provider.into(),
        local_context: None,
        base,
        remote: false,
        key,
        session: "test-stable-session".into(),
        client: Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("BlackCore/", env!("CARGO_PKG_VERSION")))
            .read_timeout(Duration::from_secs(60))
            .build()
            .unwrap(),
    }
}

pub(crate) async fn live_local(mut base_url: String, key: String, model: String) {
    if !base_url.ends_with("/v1") {
        base_url = format!("{}/v1", base_url.trim_end_matches('/'));
    }
    let (base, remote) = endpoint("builtin", &base_url).unwrap();
    assert!(!remote);
    let api = server(base, "builtin", key);
    let metadata = discovery::load(&api, "ai.models").await.unwrap();
    let entry = metadata["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == model)
        .expect("Запущенная модель отсутствует в списке");
    eprintln!("Метаданные локальной модели {entry}");
    let payload = json!({"id":"local","model":model,"maxTokens":128,"temperature":0.0,
        "messages":[{"role":"user","content":"Reply with the single word HELLO. /no_think"}]});
    let (_tx, rx) = watch::channel(false);
    let count = AtomicUsize::new(0);
    let reply = chat(&api, &payload, rx, |_| {
        count.fetch_add(1, Ordering::Relaxed);
    })
    .await
    .unwrap();
    assert!(count.load(Ordering::Relaxed) > 0);
    assert_eq!(reply["cancelled"], false);
    assert!(
        !field(&reply, "text").is_empty(),
        "Нет текста локального ответа"
    );
    assert!(positive(&reply["stats"]["inputTokens"]).is_some());
    assert!(positive(&reply["stats"]["outputTokens"]).is_some());
    eprintln!(
        "Потоковых событий {}. Статистика {}",
        count.load(Ordering::Relaxed),
        reply["stats"]
    );
    let payload = json!({"id":"stop","model":model,"maxTokens":256,
        "messages":[{"role":"user","content":"List the integers from one to one hundred as words."}]});
    let (tx, rx) = watch::channel(false);
    let partial = chat(&api, &payload, rx, |_| {
        tx.send_replace(true);
    })
    .await
    .unwrap();
    assert_eq!(partial["cancelled"], true);
    assert!(partial["stats"]["ttftMs"].is_number());
    assert_eq!(partial["edits"], json!([]));
    eprintln!("Генерация остановлена после получения первого фрагмента.");
}

#[tokio::test]
#[ignore = "Reads the public Go catalog without a key or a generation request"]
async fn go_live_catalog() {
    let (base, remote) = endpoint("opencode", "").unwrap();
    assert!(remote);
    let mut api = server(base, "opencode", String::new());
    api.remote = true;
    api.session.clear();
    let data = discovery::load(&api, "ai.models").await.unwrap();
    let models = data["models"].as_array().unwrap();
    assert!(!models.is_empty());
    eprintln!(
        "Go chat models ({}): {:?}",
        models.len(),
        models.iter().map(|m| &m["id"]).collect::<Vec<_>>()
    );
}

#[test]
fn nvidia_requires_network_and_explicit_chat_consent() {
    let input = json!({"provider":"nvidia","baseUrl":"http://localhost:1234"});
    assert_eq!(
        endpoint("nvidia", "http://localhost:1234").unwrap(),
        ("https://integrate.api.nvidia.com/v1".to_owned(), true)
    );
    for op in ["ai.models", "ai.chat"] {
        assert!(Server::new(&input, true, op)
            .err()
            .unwrap()
            .contains("Офлайн"));
    }
    assert!(Server::new(&input, false, "ai.chat")
        .err()
        .unwrap()
        .contains("Подтвердите"));
    let catalog = Server::new(&input, false, "ai.models").unwrap();
    assert!(catalog.key.is_empty());
    let req = catalog.request(Method::GET, "/models").build().unwrap();
    assert_eq!(
        req.url().as_str(),
        "https://integrate.api.nvidia.com/v1/models"
    );
    assert!(req.headers().get("authorization").is_none());
}

#[tokio::test]
#[ignore = "Reads the public NVIDIA catalog without a key or a generation request"]
async fn nvidia_live_catalog() {
    let catalog = Server::new(&json!({"provider":"nvidia"}), false, "ai.models").unwrap();
    assert!(catalog.remote && catalog.key.is_empty());
    let value = discovery::load(&catalog, "ai.models").await.unwrap();
    let list = value["models"].as_array().unwrap();
    assert!(!list.is_empty());
    eprintln!(
        "NVIDIA catalog: {} candidate models, Qwen4 present: {}",
        list.len(),
        list.iter().any(|m| m["id"] == NVIDIA_QWEN4)
    );
}

#[tokio::test]
#[ignore = "Reads the public OpenRouter catalog without a key or a generation request"]
async fn openrouter_live_catalog() {
    let catalog = Server::new(&json!({"provider":"openrouter"}), false, "ai.models").unwrap();
    assert!(catalog.remote && catalog.key.is_empty());
    let result = discovery::load(&catalog, "ai.models").await.unwrap();
    let list = result["models"].as_array().unwrap();
    assert!(!list.is_empty());
    assert!(list.iter().all(|m| free::openrouter_id(field(m, "id"))
        && m["inputPrice"] == 0.0
        && m["outputPrice"] == 0.0));
    eprintln!(
        "OpenRouter: {} free models, router present: {}",
        list.len(),
        list.iter().any(|m| m["id"] == "openrouter/free")
    );
}

#[test]
fn free_provider_connection_policy() {
    for (provider, base) in [
        ("groq", "https://api.groq.com/openai/v1"),
        ("openrouter", "https://openrouter.ai/api/v1"),
    ] {
        let data = json!({"provider":provider,"baseUrl":"https://example.invalid"});
        assert_eq!(
            endpoint(provider, "https://example.invalid").unwrap(),
            (base.to_owned(), true)
        );
        for op in ["ai.chat", "ai.models", "ai.usage"] {
            assert!(Server::new(&data, true, op)
                .err()
                .unwrap()
                .contains("Офлайн"));
            assert_eq!(
                check_key(provider, op, "").is_ok(),
                provider == "openrouter" && op == "ai.models"
            );
        }
        assert!(Server::new(&data, false, "ai.chat")
            .err()
            .unwrap()
            .contains("Подтвердите"));
    }
    for confirmation in [Value::Null, json!(false), json!("true")] {
        let input =
            json!({"provider":"groq","cloudConfirmed":true,"groqFreeConfirmed":confirmation});
        assert!(Server::new(&input, false, "ai.chat")
            .err()
            .unwrap()
            .contains("Free"));
    }
    let public = Server::new(&json!({"provider":"openrouter"}), false, "ai.models").unwrap();
    assert!(public
        .request(Method::GET, "/models")
        .build()
        .unwrap()
        .headers()
        .get("authorization")
        .is_none());
}

#[test]
fn free_catalog_and_chat_reject_paid_or_malformed_models() {
    let mut model = json!({"id":"vendor/model-v1.2:free","pricing":{"prompt":"0","completion":0},
        "architecture":{"input_modalities":["text"],"output_modalities":["text"]}});
    for (key, price) in [
        ("prompt", Value::Null),
        ("completion", json!("0.01")),
        ("request", json!(1)),
        ("internal_reasoning", json!("-1")),
        ("image", json!("1e-500")),
        ("overrides", json!([{"prompt":"0.02"}])),
    ] {
        let mut priced = model.clone();
        priced["pricing"][key] = price;
        assert!(free::openrouter_item(&priced).is_none());
    }
    let mut data = json!({"messages":[{"role":"user","content":"test"}],"groqFreeConfirmed":true});
    for id in [
        "vendor/paid",
        "vendor/model:online:free",
        "vendor/model:free:online",
        "vendor/model:free ",
        "/model:free",
        "vendor/:free",
        "vendor/a/b:free",
        "../model:free",
        "vendor/a,other:free",
        "vendor/a\n:free",
        "openrouter/auto",
        "openai/gpt-oss-safeguard-20b",
    ] {
        model["id"] = id.into();
        data["model"] = id.into();
        assert!(free::openrouter_item(&model).is_none());
        assert!(requests::body("openrouter", &data).is_err());
        assert!(requests::body("groq", &data).is_err());
    }
}

#[tokio::test]
async fn free_quota_error_includes_retry_delay() {
    let (url, wire) = fixture(
        "429 Too Many Requests\r\nRetry-After: 34",
        json!({"error":{"message":"quota"}}).to_string(),
    )
    .await;
    let error = server(url, "openrouter", "test-token".into())
        .get("/key")
        .await
        .unwrap_err();
    assert!(error.contains("429") && error.contains("через 34 с."));
    assert!(wire.await.unwrap().starts_with("GET /key "));
}

#[tokio::test]
async fn openrouter_catalog_and_private_quota() {
    let item = json!({"id":"vendor/model-v1.2:free","name":"Model","context_length":4096,
        "pricing":{"prompt":"0","completion":0,"request":"0.000"},
        "architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},
        "supported_parameters":["tools","temperature"]});
    let mut audio = item.clone();
    audio["id"] = "vendor/audio:free".into();
    audio["architecture"]["output_modalities"] = json!(["audio"]);
    let (url, wire) = fixture("200 OK", json!({"data":[audio,item,item]}).to_string()).await;
    let result = discovery::load(&server(url, "openrouter", String::new()), "ai.models")
        .await
        .unwrap();
    assert!(wire.await.unwrap().starts_with("GET /models "));
    assert_eq!(result["models"].as_array().unwrap().len(), 1);
    let m = &result["models"][0];
    assert_eq!(m["context"], 4096);
    assert_eq!(m["name"], "Model");
    assert_eq!(m["vision"], true);
    assert_eq!(m["tools"], true);
    assert_eq!(m["inputPrice"], 0.0);
    for (quota, expected) in [
        (
            json!({"limit":50,"remaining":0,"used":50}),
            json!({"limit":50,"remaining":0}),
        ),
        (
            json!({"remaining":"invalid"}),
            json!({"limit":null,"remaining":null}),
        ),
    ] {
        let (url, wire) = fixture(
            "200 OK",
            json!({"data":{"label":"secret","limit":99,
            "free_model_daily_requests":quota}})
            .to_string(),
        )
        .await;
        let usage = discovery::load(&server(url, "openrouter", "test-token".into()), "ai.usage")
            .await
            .unwrap();
        let request = wire.await.unwrap();
        assert!(request.starts_with("GET /key "));
        assert!(request
            .to_lowercase()
            .contains("authorization: bearer test-token"));
        assert_eq!(usage, expected);
    }
}

#[tokio::test]
async fn groq_catalog_requires_active_free_chat_model() {
    let (url, wire) = fixture(
        "200 OK",
        json!({"data":[
            {"id":"openai/gpt-oss-20b","active":true,"context_window":131072},
            {"id":"openai/gpt-oss-120b","active":false},
            {"id":"openai/gpt-oss-120b"},
            {"id":"qwen/qwen3.8-27b","active":true},
            {"id":"openai/gpt-oss-safeguard-20b","active":true},
            {"id":"other/model","active":true}
        ]})
        .to_string(),
    )
    .await;
    let result = discovery::load(&server(url, "groq", "test-token".into()), "ai.models")
        .await
        .unwrap();
    let request = wire.await.unwrap();
    assert!(request.starts_with("GET /models "));
    assert!(request
        .to_lowercase()
        .contains("authorization: bearer test-token"));
    let list = result["models"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["id"], "openai/gpt-oss-20b");
    assert_eq!(list[0]["context"], 131072);
    assert_eq!(list[0]["vision"], false);
    assert_eq!(list[1]["vision"], true);
}

#[tokio::test]
async fn free_chat_streams_and_rate_limits() {
    for (provider, id) in [
        ("openrouter", "openrouter/free"),
        ("openrouter", "vendor/model:free"),
        ("groq", "openai/gpt-oss-120b"),
    ] {
        let usage = json!({"prompt_tokens":12,"completion_tokens":3});
        let event = if provider == "groq" {
            json!({"x_groq":{"usage":usage}})
        } else {
            json!({"usage":usage})
        };
        let stream = sse(vec![
            json!({"choices":[{"delta":{"content":"OK"},"finish_reason":"stop"}]}),
            event,
        ]) + "data: [DONE]\n\n";
        let (url, wire) = fixture("200 OK\r\nx-ratelimit-limit-requests: 100\r\nx-ratelimit-remaining-requests: 0\r\nx-ratelimit-limit-tokens: 8000\r\nx-ratelimit-remaining-tokens: unknown",stream).await;
        let api = server(url, provider, "test-token".into());
        let input = json!({"model":id,"maxTokens":30,"messages":[{"role":"user","content":"test"}],
            "cloudConfirmed":true,"groqFreeConfirmed":true,"plugins":[{"id":"web"}],"models":["paid"]});
        let (_tx, rx) = watch::channel(false);
        let result = chat(&api, &input, rx, |_| {}).await.unwrap();
        assert_eq!(result["text"], "OK");
        assert_eq!(result["stats"]["inputTokens"], 12);
        assert_eq!(result["stats"]["outputTokens"], 3);
        let request = wire.await.unwrap();
        let (head, raw) = request.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("POST /chat/completions "));
        assert!(head
            .to_lowercase()
            .contains("authorization: bearer test-token"));
        let body: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(body["model"], id);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("plugins").is_none() && body.get("models").is_none());
        if provider == "groq" {
            assert_eq!(body["max_completion_tokens"], 30);
            assert_eq!(
                result["stats"]["rateLimit"],
                json!({
                "requestsLimit":100,"requestsRemaining":0,"tokensLimit":8000,"tokensRemaining":null})
            );
        } else {
            assert_eq!(
                body["provider"]["max_price"],
                json!({"prompt":0,"completion":0,"request":0,"image":0})
            );
            assert!(result["stats"].get("rateLimit").is_none());
        }
    }
    let (url, wire) = fixture("429 Too Many Requests\r\nRetry-After: 34", "{}".into()).await;
    let err = server(url, "groq", "test-token".into())
        .get("/models")
        .await
        .unwrap_err();
    assert!(err.contains("HTTP 429") && err.contains("34 с"));
    wire.await.unwrap();
}

#[tokio::test]
async fn nvidia_model_list_and_stream() {
    let (url, catalog) = fixture(
        "200 OK",
        json!({"data":[
            {"id":"nvidia/nv-embedqa-mistral-7b-v2"},
            {"id":"nvidia/ai-synthetic-video-detector"},
            {"id":"nvidia/unknown","supported_endpoints":["/v1/embeddings"]},
            {"id":"vendor/new-chat"},
            {"id":NVIDIA_QWEN4},{"id":NVIDIA_QWEN4}
        ]})
        .to_string(),
    )
    .await;
    let api = server(format!("{url}/v1"), "nvidia", String::new());
    let list = discovery::load(&api, "ai.models").await.unwrap();
    assert!(catalog.await.unwrap().starts_with("GET /v1/models "));
    assert_eq!(list["models"].as_array().unwrap().len(), 2);
    assert_eq!(list["models"][0]["reasoning"], json!(["off", "on"]));
    assert_eq!(list["models"][0]["tools"], true);
    assert_eq!(list["models"][1]["id"], "vendor/new-chat");

    let events = sse(vec![
        json!({"choices":[{"delta":{"reasoning_content":"мысль"}}]}),
        json!({"choices":[{"delta":{"content":"Тест "}}]}),
        json!({"choices":[{"delta":{"content":"готов"},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":16,"completion_tokens":5}}),
    ]) + "data: [DONE]\n\n";
    let (url, wire) = fixture("200 OK", events).await;
    let api = server(format!("{url}/v1"), "nvidia", "test-token".into());
    let mut input = json!({"id":"test","model":NVIDIA_QWEN4, "maxTokens":4096,
        "reasoning":"on","messages":[{"role":"user","content":"Тест"}]});
    let (_tx, rx) = watch::channel(false);
    let reply = chat(&api, &input, rx, |_| {}).await.unwrap();
    assert_eq!(reply["text"], "Тест готов");
    assert_eq!(reply["reasoning"], "мысль");
    assert_eq!(reply["stats"]["outputTokens"], 5);
    let request = wire.await.unwrap();
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    let head = head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/chat/completions "));
    assert!(head.contains("authorization: bearer test-token"));
    assert!(head.contains("accept: text/event-stream"));
    assert!(!head.contains("x-opencode-session"));
    let payload: Value = serde_json::from_str(body).unwrap();
    assert_eq!(payload["model"], NVIDIA_QWEN4);
    assert_eq!(payload["stream"], true);
    assert_eq!(payload["max_tokens"], 4096);
    assert_eq!(payload["chat_template_kwargs"]["enable_thinking"], true);
    for key in [
        "input",
        "stream_options",
        "reasoning_effort",
        "reasoning_budget_tokens",
        "timings_per_token",
    ] {
        assert!(payload.get(key).is_none());
    }
    input["reasoning"] = "off".into();
    assert_eq!(
        requests::body("nvidia", &input).unwrap()["chat_template_kwargs"]["enable_thinking"],
        false
    );
    input["model"] = "vendor/other".into();
    input["reasoning"] = Value::Null;
    assert!(requests::body("nvidia", &input)
        .unwrap()
        .get("chat_template_kwargs")
        .is_none());
    assert!(!api
        .error(401, &json!({"message":"test-token"}))
        .contains("test-token"));
}

#[test]
fn endpoint_policy() {
    assert_eq!(
        endpoint("lmstudio", "http://localhost:1234").unwrap(),
        ("http://127.0.0.1:1234/v1".to_string(), false)
    );
    assert!(!endpoint("compatible", "http://[::1]:8000").unwrap().1);
    assert!(
        endpoint("compatible", "http://127.0.0.1.example.org")
            .unwrap()
            .1
    );
    assert!(endpoint("compatible", "https://username:secret@host").is_err());
    assert!(endpoint("builtin", "http://192.168.10.1").is_err());
    assert!(endpoint("openai", "http://127.0.0.1").unwrap().1);
    assert!(Server::new(&json!({"provider":"opencode"}), true, "ai.models").is_err());
    assert!(Server::new(
        &json!({"provider":"compatible","baseUrl":"https://example.org"}),
        false,
        "ai.chat"
    )
    .is_err());
}

#[test]
fn stop_is_scoped_and_jobs_are_cleaned_up() {
    let id = uuid::Uuid::new_v4().to_string();
    let (job, rx) = Job::start(id.clone()).unwrap();
    assert!(Job::start(id.clone()).is_err());
    assert!(!*rx.borrow());
    running().get(&id).unwrap().send_replace(true);
    assert!(*rx.borrow());
    drop(job);
    assert!(!running().contains_key(&id));
}

// Local, single-use fixture. Never connects to a third party or reads any real credential.
async fn fixture(status: &str, content: String) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = vec![];
        loop {
            let mut chunk = [0; 4096];
            let n = socket.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(head) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..head]).to_ascii_lowercase();
                let content = headers
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length:"))
                    .and_then(|s| s.trim().parse::<usize>().ok())
                    .unwrap_or_default();
                if bytes.len() >= head + 4 + content {
                    break;
                }
            }
        }
        let http = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: text/event-stream\r\n\r\n{content}",content.len());
        socket.write_all(http.as_bytes()).await.unwrap();
        String::from_utf8(bytes).unwrap()
    });
    (url, task)
}

async fn exchange(provider: &str, content: String, tools: bool) -> (JsonResult, String) {
    let (url, task) = fixture("200 OK", content).await;
    let api = server(url, provider, "test-token".into());
    let input = json!({"id":"test","model":"test-model","tools":tools,"messages":[{"role":"user","content":"test"}]});
    let (_tx, rx) = watch::channel(false);
    let reply = chat(&api, &input, rx, |_| {}).await;
    (reply, task.await.unwrap())
}

fn sse(events: Vec<Value>) -> String {
    events
        .into_iter()
        .map(|event| format!("data: {event}\r\n\r\n"))
        .collect()
}

#[tokio::test]
async fn go_session_headers_and_native_tools() {
    let body = sse(vec![
        json!({"choices":[{"delta":{"content":"Проверка "}}]}),
        json!({"choices":[{"delta":{"content":"готова","tool_calls":[{"index":0,"function":{
            "name":"propose_edit","arguments":"{\"path\":\"file.rs\","}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{
            "arguments":"\"content\":\"новый текст\",\"delete\":false}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":12,"cost":0.0}}),
    ]) + "data: [DONE]\n\n";
    let (r, req) = exchange("opencode", body.clone(), true).await;
    let reply = r.unwrap();
    assert_eq!(reply["text"], "Проверка готова");
    assert_eq!(reply["edits"][0]["content"], "новый текст");
    assert_eq!(reply["stats"]["outputTokens"], 12);
    let req = req.to_ascii_lowercase();
    for required in [
        "post /openai/v1/chat/completions ",
        "user-agent: blackcore/",
        "x-opencode-session: test-stable-session",
        "authorization: bearer test-token",
    ] {
        assert!(req.contains(required));
    }
    assert!(exchange("opencode", body, false).await.0.is_err());
}

#[tokio::test]
async fn interrupted_sse_is_not_reported_as_success() {
    let body = sse(vec![json!({"choices":[{"delta":{"content":"часть"}}]})]);
    let (r, _) = exchange("compatible", body, false).await;
    assert!(r.unwrap_err().contains("прервалось"));
}

#[tokio::test]
async fn http_errors_do_not_expose_keys() {
    let (url, job) = fixture(
        "401 Unauthorized",
        json!({"error":{"message":"secret-token"}}).to_string(),
    )
    .await;
    let api = server(url, "opencode", "secret-token".to_owned());
    let err = api.get("/v1/usage").await.unwrap_err();
    job.await.unwrap();
    assert!(err.contains("401"));
    assert!(!err.contains("secret"));
    let error = api.get("/v1/models").await.unwrap_err();
    assert!(error.contains("подключиться"));
}

#[tokio::test]
async fn responses_messages_and_gemini_events() {
    let openai = sse(vec![
        json!({"type":"response.output_text.delta","delta":"A"}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":11,"output_tokens":1}}}),
    ]);
    let anthropic = sse(vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":11}}}),
        json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"A"}}),
        json!({"type":"message_delta","usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
    ]);
    let gemini = sse(vec![
        json!({"candidates":[{"content":{"parts":[{"text":"A"}]},"finishReason":"STOP"}],
        "usageMetadata":{"promptTokenCount":11,"candidatesTokenCount":1}}),
    ]);
    for (provider, body) in [
        ("openai", openai),
        ("anthropic", anthropic),
        ("gemini", gemini),
    ] {
        let res = exchange(provider, body, false).await.0.unwrap();
        assert_eq!(res["text"], "A");
        assert_eq!(res["stats"]["inputTokens"], 11);
        assert_eq!(res["stats"]["outputTokens"], 1);
        assert!(res["stats"]["cost"].is_null());
    }
}
