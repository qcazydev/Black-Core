//! Public Hugging Face GGUF catalogue. Only the Hub API chooses download
//! objects and hashes. No repository code, cookies, remote paths or tokens
//! enter the loader. Finished files use the standard local model library.
use super::*;
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::io::Write;
use tokio::io::AsyncReadExt;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
};

const OFFLINE: &str = "Для каталога Hugging Face выключите офлайн-режим.";
const RESTRICTED: &str = "Доступ ограничен. Проверьте условия на Hugging Face. Разрешённый файл можно импортировать вручную.";
const PAGE: usize = 8;
const MAX_PARTS: usize = 256;
const MAX_JOBS: usize = 32;
const MAX_METADATA: usize = 4 * 1024 * 1024;
static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
static STOP_NETWORK: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && !id.starts_with(['-', '.'])
        && !id.ends_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn check_repo(repo: &str, revision: &str) -> Result<()> {
    if repo.split('/').count() > 2
        || !repo.split('/').all(valid_id)
        || ![40, 64].contains(&revision.len())
        || !revision.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Не удалось определить репозиторий и ревизию модели.".into());
    }
    Ok(())
}

fn file_name(remote: &str) -> Result<&str> {
    let name = remote.rsplit('/').next().unwrap_or_default();
    let reserved = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(reserved.as_str(), "AUX" | "NUL" | "CON" | "PRN")
        || reserved
            .strip_prefix("COM")
            .or_else(|| reserved.strip_prefix("LPT"))
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    if remote.len() > 480
        || name.len() > 180
        || !name.to_ascii_lowercase().ends_with(".gguf")
        || device
        || remote.split('/').any(|s| {
            s.is_empty()
                || s.starts_with(['.', ' '])
                || s.ends_with(['.', ' '])
                || s.chars()
                    .any(|c| !c.is_alphanumeric() && !"-_ .()+".contains(c))
        })
    {
        return Err("Недопустимое имя файла GGUF.".into());
    }
    Ok(name)
}

fn hub_url(segments: &[&str]) -> Url {
    let mut url = Url::parse("https://huggingface.co/").unwrap();
    url.path_segments_mut()
        .unwrap()
        .pop_if_empty()
        .extend(segments);
    url
}

fn repo_url(repo: &str, revision: &str, file: Option<&str>) -> Result<Url> {
    check_repo(repo, revision)?;
    let mut path = vec![];
    if file.is_none() {
        path.extend(["api", "models"]);
    }
    path.extend(repo.split('/'));
    path.extend([
        if file.is_some() {
            "resolve"
        } else {
            "revision"
        },
        revision,
    ]);
    if let Some(name) = file {
        path.extend(name.split('/'));
    }
    let mut url = hub_url(&path);
    if file.is_none() {
        url.set_query(Some("blobs=true"));
    }
    Ok(url)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn label(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

fn next_cursor(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let link = headers.get("link")?.to_str().ok()?;
    let item = link.split(',').find(|s| s.contains("rel=\"next\""))?;
    let url = Url::parse(item.trim().strip_prefix('<')?.split_once('>')?.0).ok()?;
    // Only copy an opaque cursor, never follow arbitrary URLs from the header.
    let cursor = url
        .query_pairs()
        .find(|(k, _)| k == "cursor")?
        .1
        .into_owned();
    (cursor.len() <= 2048).then_some(cursor)
}

async fn get(url: Url, limit: usize) -> Result<(Vec<u8>, Option<String>)> {
    let cancel = STOP_NETWORK.notified();
    if crate::app::is_offline() {
        return Err(OFFLINE.into());
    }
    let read = async {
        let mut response = fetch_public(url, 0, None, None).await?;
        let cursor = next_cursor(response.headers());
        let mut bytes = vec![];
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Hugging Face прервал передачу данных.")?
        {
            if crate::app::is_offline() {
                return Err(OFFLINE.into());
            }
            if bytes.len() + chunk.len() > limit {
                return Err("Слишком большой ответ каталога.".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((bytes, cursor))
    };
    tokio::select! {
        biased;
        _=cancel => Err(OFFLINE.into()),
        r=tokio::time::timeout(Duration::from_secs(30),read) => r.map_err(|_| "Hugging Face не ответил вовремя.")?,
    }
}

async fn metadata(url: Url) -> Result<(Value, Option<String>)> {
    let (bytes, next) = get(url, MAX_METADATA).await?;
    let data =
        serde_json::from_slice(&bytes).map_err(|_| "Некорректный ответ API Hugging Face.")?;
    Ok((data, next))
}

fn public(model: &Value) -> bool {
    model["private"] == false && model["gated"] == false && model["disabled"] != true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Part {
    file: String,
    size: u64,
    sha256: String,
}
impl Part {
    fn name(&self) -> &str {
        self.file.rsplit('/').next().unwrap_or_default()
    }
    fn valid(&self) -> bool {
        (24..=MAX_FILE).contains(&self.size)
            && file_name(&self.file).is_ok()
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Spec {
    repo: String,
    revision: String,
    parts: Vec<Part>,
}
impl Spec {
    fn first(&self) -> &str {
        &self.parts[0].file
    }
    fn total(&self) -> u64 {
        self.parts.iter().map(|p| p.size).sum()
    }
    fn validate(&self) -> Result<()> {
        check_repo(&self.repo, &self.revision)?;
        if self.parts.is_empty()
            || self.parts.len() > MAX_PARTS
            || !self.parts.iter().all(Part::valid)
        {
            return Err("Требуются корректные имена, размеры и SHA-256 всех частей.".into());
        }
        let first = Path::new(self.first());
        if let Some((base, no, count)) = split_name(first) {
            if no != 1
                || count < 2
                || count != self.parts.len() as u64
                || self.parts.iter().enumerate().any(|(i, p)| {
                    let path = shard_path(first, base, i as u64 + 1, count);
                    !path
                        .to_string_lossy()
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(&p.file)
                })
            {
                return Err("Неполный комплект GGUF.".into());
            }
        } else if self.parts.len() != 1 {
            return Err("Разные варианты GGUF в одном комплекте.".into());
        }
        Ok(())
    }
}

fn variants(model: &Value) -> Vec<Spec> {
    let repo = text(model, "id");
    let revision = text(model, "sha");
    if check_repo(repo, revision).is_err() || !public(model) {
        return vec![];
    }
    let mut groups = std::collections::BTreeMap::<String, Vec<Part>>::new();
    for file in model["siblings"].as_array().into_iter().flatten() {
        let remote = text(file, "rfilename");
        let Ok(name) = file_name(remote) else {
            continue;
        };
        if name.to_ascii_lowercase().starts_with("mmproj") {
            continue;
        }
        let size = file["size"].as_u64().unwrap_or_default();
        if file["lfs"]["size"].as_u64().is_some_and(|n| n != size) {
            continue;
        }
        let entry = Part {
            file: remote.into(),
            size,
            sha256: text(&file["lfs"], "sha256").to_ascii_lowercase(),
        };
        let key = first_path(Path::new(remote))
            .to_string_lossy()
            .to_ascii_lowercase();
        groups.entry(key).or_default().push(entry);
    }
    let mut result: Vec<_> = groups
        .into_values()
        .filter_map(|mut parts| {
            parts.sort_by(|a, b| a.file.cmp(&b.file));
            let spec = Spec {
                repo: repo.into(),
                revision: revision.into(),
                parts,
            };
            spec.validate().ok().map(|_| spec)
        })
        .collect();
    result.sort_by_key(Spec::total);
    result
}

async fn repo_data(repo: &str, revision: &str) -> Json {
    let (model, _) = metadata(repo_url(repo, revision, None)?).await?;
    if text(&model, "id") != repo || text(&model, "sha") != revision {
        return Err("Ревизия изменилась. Обновите результаты поиска.".into());
    }
    if !public(&model) {
        return Err(RESTRICTED.into());
    }
    Ok(model)
}

async fn resolve(repo: &str, revision: &str, file: &str) -> Result<Spec> {
    let model = repo_data(repo, revision).await?;
    variants(&model)
        .into_iter()
        .find(|s| s.first() == file)
        .ok_or("Не найден полный набор GGUF с размерами и SHA-256.".into())
}

fn quant(name: &str) -> String {
    let path = Path::new(name);
    let stem = split_name(path)
        .map(|p| p.0)
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("");
    stem.to_ascii_uppercase()
        .split(['-', '.'])
        .rev()
        .find(|s| {
            matches!(*s, "BF16" | "FP16" | "F16" | "F32" | "FP32")
                || ["IQ", "TQ", "Q", "MXFP", "NVFP"].iter().any(|p| {
                    s.strip_prefix(p).is_some_and(|v| {
                        v.starts_with(|c: char| c.is_ascii_digit()) && v.len() <= 20
                    })
                })
        })
        .unwrap_or("Другое")
        .to_owned()
}

fn summary(model: &Value, error: Option<String>) -> Value {
    let gguf = &model["gguf"];
    let data = &model["cardData"];
    let tags: Vec<_> = model["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(60)
        .map(|s| label(s, 80))
        .collect();
    let license = match &data["license"] {
        Value::String(s) => label(s, 120),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .take(6)
            .map(|s| label(s, 64))
            .collect::<Vec<_>>()
            .join(", "),
        _ => tags
            .iter()
            .find_map(|s| s.strip_prefix("license:"))
            .unwrap_or("")
            .to_string(),
    };
    let entries:Vec<_>=variants(model).into_iter().map(|s|json!({
        "file":s.first(),"quant":quant(s.first()),"size":s.total(),
        "files":s.parts.iter().map(|p|json!({"file":p.file,"size":p.size})).collect::<Vec<_>>()
    })).collect();
    json!({"repo":text(model,"id"),"revision":text(model,"sha"),
        "license":license,"tags":tags,"task":label(text(model,"pipeline_tag"),80),
        "architecture":label(text(gguf,"architecture"),64),"parameters":gguf["total"].as_u64(),
        "context":gguf["context_length"].as_u64(),"downloads":model["downloads"].as_u64(),
        "variants":entries,"error":error})
}

async fn search(input: &Value) -> Json {
    let query = text(input, "query").trim();
    let author = text(input, "author").trim();
    let cursor = text(input, "cursor");
    if query.len() > 180
        || query.chars().any(char::is_control)
        || cursor.len() > 2048
        || (!author.is_empty() && !valid_id(author))
    {
        return Err("Проверьте запрос и имя автора Hugging Face.".into());
    }
    let mut url = hub_url(&["api", "models"]);
    {
        let mut args = url.query_pairs_mut();
        args.append_pair("filter", "gguf")
            .append_pair("sort", "downloads")
            .append_pair("direction", "-1")
            .append_pair("limit", &PAGE.to_string());
        if !query.is_empty() {
            args.append_pair("search", query);
        }
        if !author.is_empty() {
            args.append_pair("author", author);
        }
        if !cursor.is_empty() {
            args.append_pair("cursor", cursor);
        }
        for field in [
            "sha",
            "gated",
            "private",
            "disabled",
            "gguf",
            "tags",
            "pipeline_tag",
            "downloads",
        ] {
            args.append_pair("expand[]", field);
        }
    }
    let (results, next) = metadata(url).await?;
    let rows = results.as_array().ok_or("Некорректный список моделей.")?;
    let models = stream::iter(
        rows.iter()
            .take(PAGE)
            .filter(|m| check_repo(text(m, "id"), text(m, "sha")).is_ok())
            .cloned()
            .collect::<Vec<_>>(),
    )
    .map(|m| async move {
        if !public(&m) {
            return summary(&m, Some(RESTRICTED.into()));
        }
        match repo_data(text(&m, "id"), text(&m, "sha")).await {
            Ok(data) => summary(&data, None),
            Err(why) => summary(&m, Some(why)),
        }
    })
    .buffered(3)
    .collect::<Vec<_>>()
    .await;
    Ok(json!({"models":models,"next":next}))
}

async fn description(input: &Value) -> Json {
    let url = repo_url(
        text(input, "repo"),
        text(input, "revision"),
        Some("README.md"),
    )?;
    let (bytes, _) = get(url, 512 * 1024).await?;
    let raw = std::str::from_utf8(&bytes)
        .map_err(|_| "Описание не в UTF-8.")?
        .trim_start_matches('\u{feff}');
    let mut metadata = raw.starts_with("---");
    let mut code = false;
    let mut lines = vec![];
    for (i, line) in raw.lines().enumerate() {
        let line = line.trim();
        if metadata {
            if i > 0 && line == "---" {
                metadata = false;
            }
            continue;
        }
        if line.starts_with("~~~") || line.starts_with("\u{60}\u{60}\u{60}") {
            code = !code;
            continue;
        }
        if code || line.len() < 20 || line.starts_with(['#', '<', '|', '!', '[']) {
            continue;
        }
        lines.push(label(line, 600));
        if lines.len() == 3 {
            break;
        }
    }
    Ok(json!(lines.join("\n")))
}

// The queue stores only pinned Hub metadata. Restart never initiates traffic:
// unfinished jobs are always recovered paused and must be resumed explicitly.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Queued,
    Downloading,
    Verifying,
    Pausing,
    Cancelling,
    Paused,
    Failed,
    Done,
}
impl Phase {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Downloading | Self::Verifying | Self::Pausing | Self::Cancelling
        )
    }
}
struct Task {
    id: String,
    spec: Spec,
    state: Phase,
    error: Option<String>,
    bytes: u64,
    part: usize,
    speed: u64,
    stop: Arc<tokio::sync::Notify>,
}
impl Task {
    fn new(id: String, spec: Spec) -> Self {
        Self {
            id,
            spec,
            state: Phase::Queued,
            error: None,
            bytes: 0,
            part: 0,
            speed: 0,
            stop: Default::default(),
        }
    }
    fn snapshot(&self, library: &Path) -> Value {
        json!({"id":self.id,"state":self.state,"error":self.error,"repo":self.spec.repo,
            "file":self.spec.first(),"bytes":self.bytes,"total":self.spec.total(),"speed":self.speed,
            "parts":self.spec.parts.len(),"part":self.part,
            "path":(self.state==Phase::Done).then(||library.join(self.spec.parts[0].name()))})
    }
    fn pause(&mut self) {
        match self.state {
            Phase::Queued => self.state = Phase::Paused,
            Phase::Downloading | Phase::Verifying => {
                self.state = Phase::Pausing;
                self.stop.notify_one()
            }
            _ => {}
        }
    }
}

struct Queue {
    library: PathBuf,
    work: PathBuf,
    tasks: Vec<Task>,
}

fn ensure_folder(dir: &Path) -> Result<()> {
    local_path(dir.parent().ok_or("Недопустимый каталог.")?)?;
    if !dir.try_exists().map_err(io_error)? {
        fs::create_dir(dir).map_err(io_error)?;
    }
    local_path(dir)?;
    if !dir.is_dir() {
        return Err("Папка загрузок недоступна.".into());
    }
    Ok(())
}

fn file_info(f: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & REPARSE != 0
    {
        return Err("Не удалось безопасно проверить временный файл.".into());
    }
    Ok(info)
}

fn stage_size(path: &Path) -> Result<u64> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.file_attributes() & REPARSE == 0 => Ok(m.len()),
        Ok(_) => Err("Неожиданный тип временного файла.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(io_error(e)),
    }
}

// Staging and library live on the same volume. Links are published in reverse
// order so the first (loadable) member only appears after the complete set.
fn same_link(a: &Path, b: &Path) -> Result<bool> {
    let identity = |path: &Path| -> Result<(u32, u32, u32)> {
        local_path(path)?;
        let info = file_info(&File::open(path).map_err(io_error)?)?;
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    };
    Ok(identity(a)? == identity(b)?)
}

fn publish(staging: &Path, library: &Path, spec: &Spec) -> Result<()> {
    local_path(staging)?;
    local_path(library)?;
    let checked = inspect_uncached(&staging.join(spec.parts[0].name()), true)?;
    if checked.size != spec.total() {
        return Err("Размер комплекта GGUF изменился во время проверки.".into());
    }
    let mut created = Vec::new();
    for part in spec.parts.iter().rev() {
        let src = staging.join(part.name());
        let dst = library.join(part.name());
        if dst.exists() && same_link(&src, &dst).unwrap_or(false) {
            continue;
        }
        if fs::hard_link(&src, &dst).is_err() {
            for name in created {
                let staged = staging.join(name);
                let target = library.join(name);
                if same_link(&staged, &target).unwrap_or(false) {
                    let _ = fs::remove_file(target);
                }
            }
            return Err("Не удалось добавить комплект. Проверьте права, поддержку жёстких ссылок и совпадение имён в библиотеке.".into());
        }
        created.push(part.name());
    }
    Ok(())
}

// Never recursively delete a directory obtained from disk, including on cancel.
fn discard(dir: &Path, spec: &Spec) -> Result<()> {
    local_path(dir)?;
    for item in spec.parts.iter().map(|p| p.name()).chain(["task.json"]) {
        let path = dir.join(item);
        if path.try_exists().map_err(io_error)? {
            local_path(&path)?;
            fs::remove_file(&path).map_err(io_error)?;
        }
    }
    fs::remove_dir(dir).map_err(io_error)
}

impl Queue {
    fn open(library: PathBuf) -> Result<Self> {
        let work = library.with_file_name("catalog-downloads");
        ensure_folder(&work)?;
        let mut tasks = vec![];
        for entry in fs::read_dir(&work).map_err(io_error)?.flatten().take(512) {
            if tasks.len() >= MAX_JOBS {
                break;
            }
            let dir = entry.path();
            let id = entry.file_name().to_string_lossy().to_string();
            if Uuid::parse_str(&id).is_err() {
                continue;
            }
            let job = dir.join("task.json");
            if local_path(&job).is_err() || !matches!(stage_size(&job), Ok(1..=1048576)) {
                continue;
            }
            let Some(spec) = fs::read(&job)
                .ok()
                .and_then(|b| serde_json::from_slice::<Spec>(&b).ok())
            else {
                continue;
            };
            if spec.validate().is_err() {
                continue;
            }
            let mut task = Task::new(id, spec);
            task.state = Phase::Paused;
            for part in &task.spec.parts {
                task.bytes += stage_size(&dir.join(part.name()))
                    .unwrap_or(0)
                    .min(part.size);
            }
            tasks.push(task);
        }
        Ok(Self {
            library,
            work,
            tasks,
        })
    }
    fn add(&mut self, spec: Spec) -> Result<String> {
        spec.validate()?;
        ensure_folder(&self.library)?;
        local_path(&self.work)?;
        if self.tasks.len() >= MAX_JOBS {
            return Err("В очереди уже 32 задания. Уберите завершённые загрузки.".into());
        }
        for part in &spec.parts {
            if self
                .library
                .join(part.name())
                .try_exists()
                .map_err(io_error)?
                || self.tasks.iter().any(|t| {
                    t.state != Phase::Done
                        && t.spec
                            .parts
                            .iter()
                            .any(|p| p.name().eq_ignore_ascii_case(part.name()))
                })
            {
                return Err("Файл с таким именем уже есть в библиотеке или очереди.".into());
            }
        }
        let id = Uuid::new_v4().to_string();
        let dir = self.work.join(&id);
        let bytes = serde_json::to_vec(&spec).map_err(|_| "Не удалось сохранить данные модели.")?;
        fs::create_dir(&dir).map_err(io_error)?;
        let mut f = File::create_new(dir.join("task.json")).map_err(io_error)?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(io_error)?;
        self.tasks.push(Task::new(id.clone(), spec));
        Ok(id)
    }
    fn snapshot(&self) -> Value {
        json!({"tasks":self.tasks.iter().map(|t|t.snapshot(&self.library)).collect::<Vec<_>>(),
            "active":self.tasks.iter().any(|t|t.state.active())})
    }
    fn control(&mut self, id: &str, action: &str) -> Result<()> {
        let index = self
            .tasks
            .iter()
            .position(|t| t.id == id)
            .ok_or("Загрузка не найдена.")?;
        let t = &mut self.tasks[index];
        match action {
            "pause" => t.pause(),
            "resume" if matches!(t.state, Phase::Paused | Phase::Failed) => {
                if crate::app::is_offline() {
                    return Err(OFFLINE.into());
                }
                t.error = None;
                t.state = Phase::Queued;
            }
            "cancel"
                if matches!(
                    t.state,
                    Phase::Downloading | Phase::Verifying | Phase::Pausing | Phase::Cancelling
                ) =>
            {
                t.state = Phase::Cancelling;
                t.stop.notify_one();
            }
            "cancel" => {
                if t.state != Phase::Done {
                    discard(&self.work.join(&t.id), &t.spec)?;
                }
                self.tasks.remove(index);
            }
            _ => return Err("Это действие сейчас недоступно.".into()),
        }
        Ok(())
    }
}

pub(super) fn pause_all() {
    STOP_NETWORK.notify_waiters();
    if let Some(q) = lock(&QUEUE).as_mut() {
        for t in &mut q.tasks {
            t.pause()
        }
    }
}

struct Job {
    id: String,
    spec: Spec,
    dir: PathBuf,
    stop: Arc<tokio::sync::Notify>,
}

impl Job {
    fn report(&self, state: Phase, part: usize, bytes: u64, speed: u64) {
        if let Some(t) = lock(&QUEUE)
            .as_mut()
            .and_then(|q| q.tasks.iter_mut().find(|t| t.id == self.id))
        {
            if matches!(t.state, Phase::Verifying | Phase::Downloading) {
                t.state = state;
                t.part = part;
                t.bytes = bytes;
                t.speed = speed;
            }
        }
    }
    async fn transfer(&self) -> Result<()> {
        if resolve(&self.spec.repo, &self.spec.revision, self.spec.first()).await? != self.spec {
            return Err("Список файлов или контрольные суммы изменились. Отмените задание и обновите поиск.".into());
        }
        let mut done = 0;
        for (i, p) in self.spec.parts.iter().enumerate() {
            self.part(i + 1, p, done).await?;
            done += p.size;
        }
        self.report(Phase::Verifying, self.spec.parts.len(), done, 0);
        Ok(())
    }
    async fn part(&self, n: usize, p: &Part, done: u64) -> Result<()> {
        local_path(&self.dir)?;
        let location = self.dir.join(p.name());
        let mut offset = stage_size(&location)?;
        if offset > p.size {
            return Err(
                "Временный файл имеет неверный размер. Отмените его и скачайте заново.".into(),
            );
        }
        let writing = offset < p.size;
        let mut options = File::options();
        options
            .read(true)
            .write(writing)
            .create(writing)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let handle = options.open(&location).map_err(io_error)?;
        let meta = file_info(&handle)?;
        if (offset < p.size && meta.nNumberOfLinks != 1)
            || handle.metadata().map_err(io_error)?.len() != offset
        {
            return Err("Временный файл был изменён вне Black Core.".into());
        }
        let mut file = tokio::fs::File::from_std(handle);
        let mut digest = Sha256::new();
        if offset > 0 {
            self.report(Phase::Verifying, n, done + offset, 0);
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let got = file.read(&mut buf).await.map_err(io_error)?;
                if got == 0 {
                    break;
                }
                digest.update(&buf[..got]);
            }
        }
        let url = repo_url(&self.spec.repo, &self.spec.revision, Some(&p.file))?;
        let mut retries = 0;
        while offset < p.size {
            self.report(Phase::Downloading, n, done + offset, 0);
            if crate::app::is_offline() {
                return Err(OFFLINE.into());
            }
            let mut response = fetch_public(url.clone(), offset, Some(p.size), None).await?;
            if response
                .content_length()
                .is_some_and(|len| len != p.size - offset)
            {
                return Err("Размер файла не совпал с данными Hugging Face.".into());
            }
            let mut tick = Instant::now();
            let mut start = offset;
            while let Ok(Some(chunk)) = response.chunk().await {
                if crate::app::is_offline() {
                    return Err(OFFLINE.into());
                }
                if offset + chunk.len() as u64 > p.size {
                    return Err("Получены лишние данные GGUF.".into());
                }
                if offset < 4 {
                    let pos = offset as usize;
                    let len = chunk.len().min(4 - pos);
                    if chunk[..len] != b"GGUF"[pos..pos + len] {
                        return Err("Сервер передал другой тип файла.".into());
                    }
                }
                file.write_all(&chunk).await.map_err(io_error)?;
                digest.update(&chunk);
                offset += chunk.len() as u64;
                let seconds = tick.elapsed().as_secs_f64();
                if seconds >= 0.35 {
                    self.report(
                        Phase::Downloading,
                        n,
                        done + offset,
                        ((offset - start) as f64 / seconds) as u64,
                    );
                    start = offset;
                    tick = Instant::now();
                }
            }
            file.flush().await.map_err(io_error)?;
            if offset < p.size {
                retries += 1;
                if retries > 3 {
                    return Err("Передача прервана. Можно продолжить скачивание.".into());
                }
                tokio::time::sleep(Duration::from_secs(retries)).await;
            }
        }
        if writing {
            file.flush().await.map_err(io_error)?;
            file.sync_all().await.map_err(io_error)?;
        }
        drop(file);
        if format!("{:x}", digest.finalize()) != p.sha256 {
            local_path(&location)?;
            fs::remove_file(location).map_err(io_error)?;
            return Err(
                "Ошибка SHA-256. Повреждённая часть удалена. Продолжите для повторного скачивания."
                    .into(),
            );
        }
        self.report(Phase::Verifying, n, done + p.size, 0);
        Ok(())
    }
}

fn schedule(q: &mut Queue) {
    if crate::app::is_offline()
        || q.tasks
            .iter()
            .any(|t| t.state.active() && t.state != Phase::Queued)
    {
        return;
    }
    let Some(t) = q.tasks.iter_mut().find(|t| t.state == Phase::Queued) else {
        return;
    };
    t.stop = Default::default();
    t.state = Phase::Downloading;
    t.speed = 0;
    let job = Job {
        id: t.id.clone(),
        spec: t.spec.clone(),
        dir: q.work.join(&t.id),
        stop: t.stop.clone(),
    };
    tauri::async_runtime::spawn(async move {
        let result = tokio::select! {
            biased;
            _=job.stop.notified()=>Err("Загрузка остановлена.".into()),
            result=job.transfer()=>result,
        };
        let mut guard = lock(&QUEUE);
        let Some(queue) = guard.as_mut() else { return };
        let Some(i) = queue.tasks.iter().position(|t| t.id == job.id) else {
            return;
        };
        let task = &mut queue.tasks[i];
        task.speed = 0;
        match task.state {
            Phase::Pausing => {
                task.state = Phase::Paused;
                task.bytes = job
                    .spec
                    .parts
                    .iter()
                    .map(|p| stage_size(&job.dir.join(p.name())).unwrap_or(0).min(p.size))
                    .sum();
            }
            Phase::Cancelling => match discard(&job.dir, &job.spec) {
                Ok(()) => {
                    queue.tasks.remove(i);
                }
                Err(e) => {
                    task.state = Phase::Failed;
                    task.error = Some(e);
                }
            },
            _ => match result.and_then(|_| publish(&job.dir, &queue.library, &job.spec)) {
                Ok(()) => {
                    task.state = Phase::Done;
                    task.bytes = job.spec.total();
                    if let Err(e) = discard(&job.dir, &job.spec) {
                        task.error = Some(e)
                    }
                }
                Err(e) => {
                    task.state = Phase::Failed;
                    task.error = Some(e);
                }
            },
        }
        schedule(queue)
    });
}

fn with_queue<T>(library: PathBuf, f: impl FnOnce(&mut Queue) -> Result<T>) -> Result<T> {
    let mut guard = lock(&QUEUE);
    if guard.is_none() {
        *guard = Some(Queue::open(library)?)
    }
    f(guard.as_mut().unwrap())
}

pub(super) async fn call(
    app: &tauri::AppHandle,
    op: &str,
    data: Value,
    library: PathBuf,
    offline: bool,
) -> Json {
    if !matches!(
        op,
        "engine.catalog.queue" | "engine.catalog.control" | "engine.catalog.hardware"
    ) && (offline || crate::app::is_offline())
    {
        return Err(OFFLINE.into());
    }
    match op {
        "engine.catalog.search" => search(&data).await,
        "engine.catalog.description" => description(&data).await,
        "engine.catalog.hardware" => {
            let runtime = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime")
            } else {
                app.path()
                    .resource_dir()
                    .map_err(|_| "Недоступен движок.")?
                    .join("runtime")
            };
            tokio::task::spawn_blocking(move || {
                let hw = tuning::hardware(&runtime)?;
                // Use the same RAM/VRAM reserves as engine.estimate. Before fetching
                // the GGUF we don't know the tensor offsets or the exact layer count.
                let estimate = tuning::assess(
                    &Info::default(),
                    &hw,
                    &json!({"backend":"cpu","context":4096}),
                )?;
                Ok(estimate)
            })
            .await
            .map_err(|_| "Не удалось получить сведения о памяти.")?
        }
        "engine.catalog.queue" => with_queue(library, |q| Ok(q.snapshot())),
        "engine.catalog.control" => with_queue(library, |q| {
            q.control(text(&data, "id"), text(&data, "action"))?;
            schedule(q);
            Ok(q.snapshot())
        }),
        "engine.catalog.download" => {
            let spec = resolve(
                text(&data, "repo"),
                text(&data, "revision"),
                text(&data, "file"),
            )
            .await?;
            with_queue(library, |q| {
                if crate::app::is_offline() {
                    return Err(OFFLINE.into());
                }
                let id = q.add(spec)?;
                schedule(q);
                Ok(json!({"id":id}))
            })
        }
        _ => Err("Неизвестная команда каталога.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> Value {
        let shard = |n| {
            json!({
                "rfilename":format!("IQ2/model-IQ2_XXS-{n:05}-of-00002.gguf"),"size":2048,
                "lfs":{"sha256":"1".repeat(64),"size":2048}
            })
        };
        json!({"id":"team/Example-GGUF","private":false,"gated":false,"sha":"a".repeat(40),
           "gguf":{"architecture":"llama","context_length":8192,"total":124000000},
           "siblings":[shard(2),shard(1),{"rfilename":"remote_model.py"},{"rfilename":"mmproj-Q8_0.gguf","size":2048,"lfs":{"size":2048,"sha256":"b".repeat(64)}}]})
    }

    #[test]
    fn pinned_verified_public_sets_only() {
        let mut m = repo();
        let s = variants(&m);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].parts.len(), 2);
        assert_eq!(s[0].total(), 4096);
        assert_eq!(s[0].first(), "IQ2/model-IQ2_XXS-00001-of-00002.gguf");
        assert_eq!(summary(&m, None)["variants"][0]["quant"], "IQ2_XXS");
        assert_eq!(quant("folder/Qwen3-0.6B-Q8_0.gguf"), "Q8_0");
        assert_eq!(quant("test.Q4_K_M.gguf"), "Q4_K_M");
        assert_eq!(quant("model-BF16.gguf"), "BF16");
        for key in ["private", "gated", "disabled"] {
            m[key] = true.into();
            assert!(variants(&m).is_empty());
            m[key] = false.into();
        }
        m["gated"] = "manual".into();
        assert!(variants(&m).is_empty());
        m = repo();
        m["siblings"][1]["lfs"]["sha256"] = "invalid".into();
        assert!(variants(&m).is_empty());
        m = repo();
        m["siblings"][0]["size"] = 1.into();
        assert!(variants(&m).is_empty());
        m = repo();
        m["siblings"][0] = m["siblings"][1].clone();
        assert!(variants(&m).is_empty());
    }

    #[test]
    fn no_user_url_device_path_or_redirect_parameters() {
        for name in [
            "file.exe",
            "../model.gguf",
            "test/../../file.gguf",
            "..\\model.gguf",
            "model.gguf:ads",
            "COM1.gguf",
            "LPT9.gguf",
            "nul.gguf",
            "a%2fb.gguf",
            "https://example.net/model.gguf",
            "d//m.gguf",
            "~/.aws/a.gguf",
        ] {
            assert!(file_name(name).is_err(), "{name}");
        }
        let rev = "c".repeat(40);
        for id in [
            "../../private",
            "t/t/x",
            "https://example.org",
            "a?foo",
            "x\\y",
            "a/..",
        ] {
            assert!(check_repo(id, &rev).is_err());
        }
        assert!(check_repo("owner/name", "main").is_err());
        let url = repo_url("owner/name", &rev, Some("nested/1 file.gguf")).unwrap();
        assert_eq!(
            url.as_str(),
            format!("https://huggingface.co/owner/name/resolve/{rev}/nested/1%20file.gguf")
        );
    }

    fn gguf(index: u16) -> Vec<u8> {
        let mut b = b"GGUF".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(1u64.to_le_bytes());
        b.extend(4u64.to_le_bytes());
        let mut field = |key: &str, kind: u32, data: &[u8]| {
            b.extend((key.len() as u64).to_le_bytes());
            b.extend(key.as_bytes());
            b.extend(kind.to_le_bytes());
            if kind == 8 {
                b.extend((data.len() as u64).to_le_bytes())
            }
            b.extend(data);
        };
        field("general.architecture", 8, b"llama");
        field("split.no", 2, &index.to_le_bytes());
        field("split.count", 2, &2u16.to_le_bytes());
        field("split.tensors.count", 5, &2u32.to_le_bytes());
        b.extend([0; 256]);
        b
    }

    #[tokio::test]
    async fn pause_recover_validate_publish_and_protect_user_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("catalog-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let lib = root.join("models");
        let mut q = Queue::open(lib.clone()).unwrap();
        let mut spec = variants(&repo()).remove(0);
        let source = [gguf(0), gguf(1)];
        for (i, p) in spec.parts.iter_mut().enumerate() {
            p.size = source[i].len() as u64;
            p.sha256 = format!("{:x}", Sha256::digest(&source[i]));
        }
        let id = q.add(spec.clone()).unwrap();
        let dir = q.work.join(&id);
        assert!(q.add(spec.clone()).is_err());
        assert_eq!(q.snapshot()["active"], true);
        q.control(&id, "pause").unwrap();
        assert_eq!(q.snapshot()["active"], false);
        let first = dir.join(spec.parts[0].name());
        let second = dir.join(spec.parts[1].name());
        fs::write(&first, &source[0][..50]).unwrap();
        drop(q);
        let mut q = Queue::open(lib.clone()).unwrap();
        assert_eq!(q.snapshot()["tasks"][0]["bytes"], 50);
        assert_eq!(q.snapshot()["tasks"][0]["state"], "paused");
        let job = Job {
            id: id.clone(),
            dir: dir.clone(),
            spec: spec.clone(),
            stop: Default::default(),
        };
        fs::write(&first, &source[1]).unwrap();
        assert!(job
            .part(1, &spec.parts[0], 0)
            .await
            .unwrap_err()
            .contains("SHA-256"));
        assert!(!first.exists());
        fs::write(&first, &source[0]).unwrap();
        job.part(1, &spec.parts[0], 0).await.unwrap();
        assert!(publish(&dir, &lib, &spec).is_err());
        fs::write(&second, &source[0]).unwrap();
        assert!(publish(&dir, &lib, &spec).is_err());
        fs::write(&second, &source[1]).unwrap();
        let dest = lib.join(spec.parts[0].name());
        fs::write(&dest, b"external").unwrap();
        assert!(publish(&dir, &lib, &spec).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"external");
        assert!(!lib.join(spec.parts[1].name()).exists());
        fs::remove_file(&dest).unwrap();
        publish(&dir, &lib, &spec).unwrap();
        q.control(&id, "cancel").unwrap();
        assert!(q.tasks.is_empty() && !dir.exists());
        assert_eq!(inspect(&dest).unwrap().size, spec.total());
        for part in spec.parts {
            fs::remove_file(lib.join(part.name())).unwrap();
        }
        fs::remove_dir(lib).unwrap();
        fs::remove_dir(q.work).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
