//! All provider traffic originates here. The WebView only receives normalized metadata,
//! generation events, token counts, and proposed changes. Nothing in this module executes tools.
mod credentials;
mod discovery;
mod free;
mod requests;
mod stats;
mod stream;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::live_local;

use reqwest::{Client, Method, RequestBuilder, Response, Url};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;

type JsonResult = Result<Value, String>;
const NVIDIA_QWEN4: &str = "qwen/qwen4-35b-a3b";
type Running = HashMap<String, watch::Sender<bool>>;
static RUNNING: LazyLock<Mutex<Running>> = LazyLock::new(Mutex::default);

fn running() -> std::sync::MutexGuard<'static, Running> {
    RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static LOCAL_GENERATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct LocalGeneration;
impl LocalGeneration {
    fn enter() -> Self {
        LOCAL_GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}
impl Drop for LocalGeneration {
    fn drop(&mut self) {
        LOCAL_GENERATIONS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
pub fn check_idle() -> Result<(), String> {
    if LOCAL_GENERATIONS.load(std::sync::atomic::Ordering::SeqCst) != 0 {
        return Err("Дождитесь окончания генерации или остановите её перед сменой модели.".into());
    }
    Ok(())
}

pub fn cancel_all() {
    for stop in running().values() {
        stop.send_replace(true);
    }
}

struct Job(String);
impl Job {
    fn start(id: String) -> Result<(Self, watch::Receiver<bool>), String> {
        let mut jobs = running();
        if jobs.contains_key(&id) {
            return Err("Запрос с таким номером уже выполняется.".into());
        }
        let (stop, rx) = watch::channel(false);
        jobs.insert(id.clone(), stop);
        Ok((Self(id), rx))
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

fn field<'a>(data: &'a Value, name: &str) -> &'a str {
    data[name].as_str().unwrap_or_default().trim()
}

fn positive(value: &Value) -> Option<f64> {
    value.as_f64().filter(|x| *x > 0. && x.is_finite())
}

fn endpoint(provider: &str, user_url: &str) -> Result<(String, bool), String> {
    let default = match provider {
        "builtin" | "compatible" => "",
        "ollama" => "http://127.0.0.1:11434",
        "lmstudio" => "http://127.0.0.1:1234/v1",
        "openai" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com/v1",
        "gemini" => "https://generativelanguage.googleapis.com/v1beta",
        "nvidia" => "https://integrate.api.nvidia.com/v1",
        "opencode" => "https://opencode.ai/inference/go",
        "openrouter" => "https://openrouter.ai/api/v1",
        "groq" => "https://api.groq.com/openai/v1",
        _ => return Err("Неизвестный провайдер.".into()),
    };
    let manual = matches!(provider, "builtin" | "compatible" | "lmstudio" | "ollama");
    let address = if manual && !user_url.is_empty() {
        user_url
    } else {
        default
    };
    let mut url =
        Url::parse(address).map_err(|_| "Укажите адрес сервера с http:// или https://.")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || address.len() > 2048
    {
        return Err("Нужен адрес HTTP(S) без пароля, параметров и фрагмента.".into());
    }
    // Avoid DNS, machine-wide proxy settings and redirects for the loopback route.
    if url.host_str() == Some("localhost") {
        url.set_host(Some("127.0.0.1"))
            .map_err(|_| "Ошибка локального адреса.")?;
    }
    let remote = !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if remote && provider == "builtin" {
        return Err("Встроенный движок должен быть на этом компьютере.".into());
    }
    let mut base = url.as_str().trim_end_matches('/').to_owned();
    if matches!(provider, "compatible" | "lmstudio") && url.path() == "/" {
        base.push_str("/v1");
    }
    if provider == "ollama" && (base.ends_with("/api") || base.ends_with("/v1")) {
        base.truncate(base.rfind('/').unwrap());
    }
    Ok((base, remote))
}

struct Server {
    provider: String,
    local_context: Option<u64>,
    base: String,
    remote: bool,
    key: String,
    session: String,
    client: Client,
}

fn check_key(provider: &str, op: &str, key: &str) -> Result<(), String> {
    let required = match provider {
        "openai" | "anthropic" | "gemini" | "groq" => true,
        "opencode" | "nvidia" | "openrouter" => op != "ai.models",
        _ => false,
    };
    if key.is_empty() && required {
        return Err("Сначала сохраните ключ API в настройках подключения.".into());
    }
    Ok(())
}

impl Server {
    fn new(data: &Value, offline: bool, op: &str) -> Result<Self, String> {
        let provider = field(data, "provider");
        let (address, internal_key, local_context) = if provider == "builtin" {
            let (url, key, ctx) = crate::engine::connection()?;
            (url, key, Some(ctx))
        } else {
            (field(data, "baseUrl").to_owned(), String::new(), None)
        };
        let (base, remote) = endpoint(provider, &address)?;
        if remote && offline {
            return Err("Офлайн-режим разрешает только серверы на этом компьютере.".into());
        }
        if remote && op == "ai.chat" && data["cloudConfirmed"] != true {
            return Err("Подтвердите отправку диалога и вложений на удалённый сервер.".into());
        }
        if provider == "groq" && op == "ai.chat" && data["groqFreeConfirmed"] != true {
            return Err("Подтвердите, что организация Groq использует тариф Free. На платном тарифе возможны списания.".into());
        }
        let key = if matches!(provider, "nvidia" | "openrouter") && op == "ai.models" {
            // These catalogs are public. Never send a key just to browse.
            String::new()
        } else if provider == "builtin" {
            internal_key
        } else {
            credentials::read(provider, &base)?.unwrap_or_default()
        };
        check_key(provider, op, &key)?;
        if remote && base.starts_with("http:") && !key.is_empty() {
            return Err("Для отправки ключа удалённому серверу требуется HTTPS.".into());
        }
        let session = field(data, "session");
        if provider == "opencode"
            && op == "ai.chat"
            && (session.is_empty()
                || session.len() > 160
                || !session.bytes().all(|c| c.is_ascii_graphic()))
        {
            return Err("Для OpenCode Go нужен постоянный идентификатор чата.".into());
        }
        crate::tls_init();
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(if remote { 15 } else { 4 }))
            .read_timeout(Duration::from_secs(if op == "ai.chat" { 300 } else { 30 }))
            .user_agent(concat!("BlackCore/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "Не удалось создать защищённое HTTP-подключение.")?;
        Ok(Self {
            provider: provider.into(),
            local_context,
            base,
            remote,
            key,
            client,
            session: session.into(),
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut req = self.client.request(method, format!("{}{path}", self.base));
        if !self.key.is_empty() {
            req = match self.provider.as_str() {
                "anthropic" => req
                    .header("x-api-key", &self.key)
                    .header("anthropic-version", "2023-06-01"),
                "gemini" => req.header("x-goog-api-key", &self.key),
                _ => req.bearer_auth(&self.key),
            };
        }
        if self.provider == "opencode" && !self.session.is_empty() {
            req = req.header("x-opencode-session", &self.session);
        }
        if self.provider == "nvidia" && path == "/chat/completions" {
            req = req.header(reqwest::header::ACCEPT, "text/event-stream");
        }
        req
    }

    fn error(&self, code: u16, payload: &Value) -> String {
        let title = match code {
            400 | 422 => "Проверьте параметры модели и размер контекста",
            401 if self.provider == "nvidia" => {
                "NVIDIA отклонила ключ. Проверьте его в разделе «Подключения → NVIDIA API»"
            }
            401 => "Ключ API отсутствует или отклонён",
            402 => "Недостаточно средств",
            403 if self.provider == "opencode" => {
                "Проверьте подписку Go и разрешения рабочего пространства"
            }
            403 if self.provider == "nvidia" => {
                "NVIDIA не разрешила доступ. Проверьте доступность модели для вашей учётной записи"
            }
            403 => "Сервер отклонил доступ",
            404 | 410 => "Модель или адрес API не найдены",
            413 => "Превышен допустимый размер данных",
            429 => "Превышена квота или частота запросов",
            500..=599 => "Сбой сервера модели",
            300..=399 => "Переадресация заблокирована",
            _ => "Ошибка ответа провайдера",
        };
        let detail = payload
            .pointer("/error/message")
            .or_else(|| payload.get("message"))
            .or_else(|| payload.get("error"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let detail = if !self.key.is_empty() {
            detail.replace(&self.key, "•••")
        } else {
            detail.to_owned()
        };
        let detail: String = detail
            .chars()
            .filter(|c| !c.is_control())
            .take(380)
            .collect();
        let mut message = title.to_owned();
        if code != 0 {
            message.push_str(&format!(" (HTTP {code})"));
        }
        // Authentication errors can echo partially masked keys. Never forward their bodies.
        if !detail.is_empty() && !matches!(code, 401 | 403) {
            message.push_str(". ");
            message.push_str(&detail);
        }
        message
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, String> {
        let response = request.send().await.map_err(network_error)?;
        let code = response.status();
        if !code.is_success() {
            let retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            let error = bounded_json(response, 64 * 1024).await.unwrap_or_default();
            let mut message = self.error(code.as_u16(), &error);
            if let (429, Some(seconds)) = (code.as_u16(), retry) {
                message.push_str(&format!(". Повторите запрос через {seconds} с."));
            }
            return Err(message);
        }
        Ok(response)
    }

    async fn json(&self, req: RequestBuilder) -> JsonResult {
        let data = bounded_json(
            self.send(req.timeout(Duration::from_secs(30))).await?,
            32 * 1024 * 1024,
        )
        .await?;
        if !data["error"].is_null() {
            return Err(self.error(0, &data));
        }
        Ok(data)
    }

    async fn get(&self, path: &str) -> JsonResult {
        self.json(self.request(Method::GET, path)).await
    }
}

async fn bounded_json(mut response: Response, max: usize) -> JsonResult {
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if bytes.len() + chunk.len() > max {
            return Err("Слишком большой ответ сервера.".into());
        }
        bytes.extend(chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| "Сервер вернул неверный JSON. Проверьте адрес API.".into())
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Время ожидания ответа истекло."
    } else if error.is_connect() {
        "Не удалось подключиться. Проверьте адрес, сертификат и состояние сервера."
    } else if error.is_builder() {
        "Некорректный адрес или заголовок запроса."
    } else {
        "Соединение прервалось. Проверьте сервер и повторите запрос."
    }
    .into()
}

pub async fn call(app: &AppHandle, op: &str, data: Value, offline: bool) -> JsonResult {
    let id = field(&data, "id");
    match op {
        "ai.key" => {
            let provider = field(&data, "provider");
            if provider == "builtin" {
                return Ok(json!({"hasKey":false}));
            }
            let (base, _) = endpoint(provider, field(&data, "baseUrl"))?;
            if let Some(key) = data["key"].as_str() {
                credentials::set(provider, &base, key.trim())?;
            }
            return Ok(json!({"hasKey": credentials::read(provider, &base)?.is_some()}));
        }
        "ai.cancel" => {
            let cancelled = if id.is_empty() {
                cancel_all();
                true
            } else if let Some(stop) = running().get(id) {
                stop.send_replace(true);
                true
            } else {
                false
            };
            return Ok(json!({"cancelled":cancelled}));
        }
        "ai.chat" if id.is_empty() => return Err("Задайте идентификатор генерации.".into()),
        "ai.chat" | "ai.models" | "ai.usage" => {}
        _ => return Err("Неизвестная операция с провайдером.".into()),
    }
    let job_id = if id.is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        id.to_owned()
    };
    let (_job, mut stop) = Job::start(job_id)?;
    // Close the race between the initial network gate and registering this job.
    // A later mode switch will signal the registered receiver through cancel_all().
    let _local = (op == "ai.chat" && data["provider"] == "builtin").then(LocalGeneration::enter);
    let server = Server::new(&data, offline || crate::app::is_offline(), op)?;
    if op == "ai.chat" {
        let emit = |delta: Value| {
            let _ = app.emit("delta", delta);
        };
        let mut data = data;
        if let Some(ctx) = server.local_context {
            // A saved conversation may have been created with a different window.
            data["context"] = ctx.into();
        }
        chat(&server, &data, stop, emit).await
    } else {
        tokio::select! {
            biased;
            _ = stop.changed() => Err("Запрос отменён.".into()),
            result = discovery::load(&server, op) => result
        }
    }
}

async fn chat(
    server: &Server,
    data: &Value,
    mut stop: watch::Receiver<bool>,
    emit: impl Fn(Value),
) -> JsonResult {
    let mut state = stream::Generation::default();
    let cancelled = tokio::select! {
        biased;
        _ = stop.changed() => true,
        result = stream::generate(server, data, &mut state, emit) => {
            result?;
            false
        }
    };
    let cancelled = cancelled || *stop.borrow();
    state.finish(data, cancelled)
}
