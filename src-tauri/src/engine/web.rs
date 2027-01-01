//! User-initiated text previews. No provider credentials, browser state or local paths.
use super::{fetch_public, validate_url, Duration, Json, Result, Url};
use serde_json::{json, Value};
use tokio::sync::Notify;

const LIMIT: usize = 256 * 1024;
const TOO_LARGE: &str = "Файл больше 256 КиБ. Выберите меньший текстовый файл.";
const OFFLINE: &str = "Для чтения ссылки разрешите доступ к сети.";
static CANCEL: Notify = Notify::const_new();

pub fn cancel() {
    CANCEL.notify_waiters();
}

fn source(raw: &str) -> Result<Url> {
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return Err("Проверьте длину и формат ссылки.".into());
    }
    let mut url = Url::parse(raw.trim()).map_err(|_| "Укажите полную ссылку HTTPS.")?;
    validate_url(&url)?;
    url.set_fragment(None);
    if url.host_str() == Some("github.com") {
        let segments: Vec<_> = url.path().split('/').skip(1).collect();
        if let [owner, repo, "blob", branch, file @ ..] = &segments[..] {
            if file.is_empty() || owner.is_empty() || repo.is_empty() || branch.is_empty() {
                return Err("Нужна ссылка на файл GitHub.".into());
            }
            let path = format!("/{owner}/{repo}/{branch}/{}", file.join("/"));
            url.set_host(Some("raw.githubusercontent.com"))
                .map_err(|_| "Проверьте ссылку GitHub.")?;
            url.set_path(&path);
            url.set_query(None);
        }
    }
    Ok(url)
}

fn preview(url: &Url, bytes: Vec<u8>) -> Json {
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "Поддерживается только текст UTF-8.")?
        .trim_start_matches('\u{feff}');
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err("Файл пуст или содержит двоичные данные.".into());
    }
    // Never pass query strings (which can include signatures) to chat.
    let name = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
    Ok(json!({"name":name,"content":text}))
}

async fn download(url: Url) -> Json {
    let mut response = fetch_public(url, 0, None, None).await?;
    if response.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err(TOO_LARGE.into());
    }
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || matches!(
            mime.as_str(),
            "application/pdf" | "application/zip" | "application/x-msdownload"
        )
    {
        return Err("По ссылке нужен текстовый файл, например код, Markdown, JSON или CSV.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Не удалось прочитать файл целиком.")?
    {
        if bytes.len() + chunk.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    preview(response.url(), bytes)
}

pub async fn read(data: &Value, offline: bool) -> Json {
    let cancelled = CANCEL.notified();
    if offline || crate::app::is_offline() {
        return Err(OFFLINE.into());
    }
    let url = source(data["url"].as_str().unwrap_or_default())?;
    tokio::select! {
        biased;
        _ = cancelled => Err("Чтение ссылки остановлено.".into()),
        result = tokio::time::timeout(Duration::from_secs(25), download(url)) =>
            result.map_err(|_|"Сервер не ответил за 25 секунд.")?,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_text_preview() {
        let gh = source("https://github.com/x/y/blob/main/a%20b.md?raw=1#L10").unwrap();
        assert_eq!(
            gh.as_str(),
            "https://raw.githubusercontent.com/x/y/main/a%20b.md"
        );
        for bad in [
            "http://example.org/a",
            "https://u:p@example.org/a",
            "file:///C:/test",
            "https://example.org:8080/a",
        ] {
            assert!(source(bad).is_err());
        }
        let url = source("https://example.org/test.txt?key=hidden#x").unwrap();
        let data = preview(&url, "\u{feff}текст\n".as_bytes().to_vec()).unwrap();
        assert_eq!(
            data,
            json!({"name":"example.org/test.txt","content":"текст\n"})
        );
        for bytes in [vec![0, 65], vec![255], vec![], vec![27, 65]] {
            assert!(preview(&url, bytes).is_err());
        }
    }
}
