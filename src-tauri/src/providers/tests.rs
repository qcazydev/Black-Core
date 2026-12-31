use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn server(base: String, provider: &str, key: String) -> Server {
    crate::tls_init();
    Server {
        provider: provider.into(),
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
