//! Private, loopback-only llama.cpp instance. Files contain data and are never
//! used as command lines. The caller only receives model IDs, never the token.
mod catalog;
mod tuning;
mod web;
use reqwest::{Client, Url};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    net::{IpAddr, TcpListener},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;
pub use web::cancel as cancel_web;
use windows_sys::Win32::{
    Storage::FileSystem::{GetDriveTypeW, FILE_SHARE_DELETE, FILE_SHARE_READ},
    System::{
        JobObjects::*,
        SystemInformation::{GetSystemWindowsDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::CREATE_NO_WINDOW,
    },
};

type Result<T> = std::result::Result<T, String>;
type Json = Result<Value>;
const MIB: u64 = 1024 * 1024;
const MAX_FILE: u64 = 512 * 1024 * MIB;
const REPARSE: u32 = 0x400;

fn io_error(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "Файл или папка модели больше не доступны по сохранённому пути. Выберите файл GGUF заново.".into(),
        std::io::ErrorKind::PermissionDenied => "Windows запретила доступ к модели. Проверьте права на файл и папку.".into(),
        std::io::ErrorKind::UnexpectedEof => "Файл GGUF обрывается до конца заголовка. Проверьте загрузку и контрольную сумму.".into(),
        _ => format!("Ошибка доступа к файлу модели: {e}"),
    }
}

// Reject UNC paths, mounted network drives, devices, ADS and junctions. This
// also prevents a directory search from following a link to a remote share.
fn local_path(path: &Path) -> Result<()> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let letter = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) if path.is_absolute() => letter,
            _ => return Err("Модели должны находиться на локальном диске".into()),
        },
        _ => return Err("Укажите полный путь к модели на локальном диске".into()),
    };
    let drive = [letter as u16, 58, 92, 0];
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
        return Err("Для моделей поддерживаются только локальные диски".into());
    }
    let mut current = PathBuf::from(format!("{}:\\", letter as char));
    for part in parts {
        match part {
            Component::RootDir => continue,
            Component::Normal(s) if !s.to_string_lossy().contains(':') => current.push(s),
            _ => return Err("Недопустимый путь к модели".into()),
        }
        if fs::symlink_metadata(&current)
            .map_err(io_error)?
            .file_attributes()
            & REPARSE
            != 0
        {
            return Err("Ссылки и точки перенаправления в пути к модели запрещены".into());
        }
    }
    Ok(())
}

#[derive(Default, Clone)]
struct Info {
    size: u64,
    tensors: u64,
    split: Option<Split>,
    arch: String,
    layers: Option<u64>,
    context: Option<u64>,
    kv_bytes: Option<u64>,
    hybrid: Option<tuning::Hybrid>,
    file_type: Option<u64>,
    weights: Option<tuning::Weights>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Split {
    // GGUF metadata numbers parts from zero, filenames from one.
    no: u64,
    count: u64,
    tensors: u64,
}

fn split_name(path: &Path) -> Option<(&str, u64, u64)> {
    let stem = path.file_stem()?.to_str()?;
    let (left, count) = stem.rsplit_once("-of-")?;
    let (base, index) = left.rsplit_once('-')?;
    if base.is_empty()
        || (index == "00001" && count == "00001")
        || [count, index]
            .iter()
            .any(|s| s.len() != 5 || !s.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Some((base, index.parse().ok()?, count.parse().ok()?))
}
fn shard_path(path: &Path, base: &str, index: u64, count: u64) -> PathBuf {
    path.with_file_name(format!("{base}-{index:05}-of-{count:05}.gguf"))
}
fn first_path(path: &Path) -> PathBuf {
    match split_name(path) {
        Some((base, index, count)) if (1..=count).contains(&index) => {
            shard_path(path, base, 1, count)
        }
        _ => path.to_owned(),
    }
}

// Read the GGUF metadata only. Size limits apply before allocation or seeking,
// even for malformed files with arbitrary lengths in the header.
struct Header<R>(R);
impl<R: Read + Seek> Header<R> {
    fn integer(&mut self, n: usize) -> Result<u64> {
        let mut b = [0; 8];
        self.0.read_exact(&mut b[..n]).map_err(io_error)?;
        Ok(u64::from_le_bytes(b))
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        if n > 256 * MIB || self.0.seek(SeekFrom::Current(n as i64)).map_err(io_error)? > 256 * MIB
        {
            return Err("Слишком большой заголовок GGUF".into());
        }
        Ok(())
    }
    fn string(&mut self) -> Result<String> {
        let len = self.integer(8)?;
        if len > 1024 {
            return Err("Повреждён заголовок GGUF".into());
        }
        let mut b = vec![0; len as usize];
        self.0.read_exact(&mut b).map_err(io_error)?;
        String::from_utf8(b).map_err(|_| "Неверная кодировка GGUF".into())
    }
    fn num_bytes(kind: u64) -> Result<usize> {
        match kind {
            0 | 1 | 7 => Ok(1),
            2 | 3 => Ok(2),
            4..=6 => Ok(4),
            10..=12 => Ok(8),
            _ => Err("Неизвестный тип метаданных GGUF".into()),
        }
    }
    fn metadata(&mut self, size: u64) -> Result<Info> {
        if self.integer(4)? != u32::from_le_bytes(*b"GGUF") as u64
            || !matches!(self.integer(4)?, 2 | 3)
        {
            return Err("Нужен файл GGUF версии 2 или 3".into());
        }
        let tensors = self.integer(8)?;
        let fields = self.integer(8)?;
        if !(1..=5_000_000).contains(&tensors) || !(1..=65536).contains(&fields) {
            return Err("В GGUF отсутствуют веса или повреждён заголовок".into());
        }
        let mut map = HashMap::new();
        let mut arch = String::new();
        let mut budget = 4_000_000;
        let mut recurrent = None;
        for _ in 0..fields {
            let key = self.string()?;
            let kind = self.integer(4)?;
            if matches!(
                key.as_str(),
                "split.no" | "split.count" | "split.tensors.count"
            ) && (map.contains_key(&key) || !matches!(kind, 0..=5 | 10 | 11))
            {
                return Err("Повреждены метаданные частей GGUF".into());
            }
            match kind {
                8 if key == "general.architecture" => arch = self.string()?,
                8 => {
                    let n = self.integer(8)?;
                    self.skip(n)?;
                }
                9 => {
                    let kind = self.integer(4)?;
                    let count = self.integer(8)?;
                    if key.ends_with(".attention.recurrent_layers")
                        && matches!(kind, 0 | 7 | 4)
                        && (1..=8192).contains(&count)
                    {
                        let width = Self::num_bytes(kind)?;
                        let flags = (0..count)
                            .map(|_| self.integer(width))
                            .collect::<Result<Vec<_>>>()?;
                        if flags.iter().all(|v| *v <= 1) {
                            recurrent = Some((key, flags));
                        }
                    } else if kind == 8 {
                        if count > budget {
                            return Err("Превышен размер словаря GGUF".into());
                        }
                        budget -= count;
                        // Most vocabulary tokens are only a few bytes. Read
                        // them from the buffer instead of seeking once per
                        // token (hundreds of thousands of Windows syscalls).
                        let mut small = [0u8; 256];
                        for item in 0..count {
                            let n = self.integer(8)?;
                            if n > 256 || item % 4096 == 0 {
                                self.skip(n)?;
                            } else {
                                self.0
                                    .read_exact(&mut small[..n as usize])
                                    .map_err(io_error)?;
                            }
                        }
                    } else {
                        self.skip(count.saturating_mul(Self::num_bytes(kind)? as u64))?;
                    }
                }
                kind => {
                    map.insert(key, self.integer(Self::num_bytes(kind)?)?);
                }
            }
        }
        let split = match (
            map.get("split.no"),
            map.get("split.count"),
            map.get("split.tensors.count"),
        ) {
            (None, None, None) => None,
            (Some(&no), Some(&count), Some(&total))
                if (1..=65535).contains(&count)
                    && no < count
                    && (tensors..=5_000_000).contains(&total)
                    && total >= count =>
            {
                if count == 1 {
                    if total != tensors {
                        return Err("Неверное количество тензоров GGUF".into());
                    }
                    None
                } else {
                    Some(Split {
                        no,
                        count,
                        tensors: total,
                    })
                }
            }
            _ => {
                return Err(
                    "Неверные поля split.no, split.count или split.tensors.count в GGUF".into(),
                )
            }
        };
        if self
            .0
            .stream_position()
            .map_err(io_error)?
            .saturating_add(tensors * 24)
            >= size
            || (arch.is_empty() && split.is_none_or(|s| s.no == 0))
            || arch == "clip"
        {
            return Err("Неполный файл или неподдерживаемый тип GGUF".into());
        }
        let value = |key: &str| {
            map.get(&format!("{arch}.{key}"))
                .copied()
                .filter(|n| (1..=16_777_216).contains(n))
        };
        let layers = value("block_count").filter(|n| *n <= 8192);
        let heads = value("attention.head_count");
        let head_dim = value("embedding_length").zip(heads).map(|(d, h)| d / h);
        let k = value("attention.key_length").or(head_dim);
        let v = value("attention.value_length").or(head_dim);
        let kv_bytes = (|| {
            let kv_heads = value("attention.head_count_kv").or(heads)?;
            (k? + v?)
                .checked_mul(2)?
                .checked_mul(kv_heads)?
                .checked_mul(layers?)
        })();
        let hybrid = recurrent.and_then(|(key, flags)| {
            if key != format!("{arch}.attention.recurrent_layers") || flags.len() as u64 != layers?
            {
                return None;
            }
            tuning::Hybrid::from_metadata(&flags, value)
        });
        Ok(Info {
            size,
            layers,
            hybrid,
            file_type: map.get("general.file_type").copied(),
            weights: self
                .tensor_sizes(
                    tensors,
                    size,
                    map.get("general.alignment").copied().unwrap_or(32),
                )
                .ok(),
            context: value("context_length"),
            kv_bytes,
            tensors,
            split,
            arch,
        })
    }
}

fn open_gguf(path: &Path, watch: bool) -> Result<(File, fs::Metadata)> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("gguf"))
    {
        return Err("Выберите локальный файл .gguf".into());
    }
    local_path(path)?;
    let mut options = File::options();
    options.read(true);
    if watch {
        // A writer may have already copied a valid header. Reject concurrent
        // write handles even when the file size was preallocated at the start.
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
    }
    let f = options.open(path).map_err(|e| {
        if watch && e.raw_os_error() == Some(32) {
            "Файл занят. После завершения копирования библиотека обновится автоматически.".into()
        } else {
            io_error(e)
        }
    })?;
    let meta = f.metadata().map_err(io_error)?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err("Неверный размер файла GGUF".into());
    }
    Ok((f, meta))
}
fn inspect(path: &Path) -> Result<Info> {
    inspect_uncached(path, false)
}
pub(crate) fn backup_model(path: &Path) -> Json {
    Ok(describe(path, &inspect(path)?, 4096))
}
fn inspect_uncached(path: &Path, watch: bool) -> Result<Info> {
    inspect_using(path, |member| {
        let (f, meta) = open_gguf(member, watch)?;
        Header(BufReader::new(f)).metadata(meta.len())
    })
}
fn inspect_using(path: &Path, mut inspect_file: impl FnMut(&Path) -> Result<Info>) -> Result<Info> {
    // Never use a path stored in an untrusted header. llama.cpp opens sibling
    // files by their standard names when passed the first part.
    let Some((base, index, count)) = split_name(path) else {
        let info = inspect_file(path)?;
        if info.split.is_some() {
            return Err(
                "Восстановите имена частей GGUF в формате модель-00001-of-00002.gguf".into(),
            );
        }
        return Ok(info);
    };
    if !(2..=65535).contains(&count)
        || !(1..=count).contains(&index)
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("gguf"))
    {
        return Err("Неверное имя части GGUF".into());
    }
    local_path(path)?;
    let mut read = |number: u64| {
        let sibling = shard_path(path, base, number, count);
        inspect_file(&sibling).map_err(|why| {
            format!("Часть {number} из {count} ({base}-{number:05}-of-{count:05}.gguf). {why}")
        })
    };
    let mut info = read(1)?;
    let spec = info
        .split
        .filter(|s| s.no == 0 && s.count == count)
        .ok_or("Имя первой части GGUF не соответствует полям split.no и split.count")?;
    for number in 2..=count {
        let part = read(number)?;
        if part.split
            != Some(Split {
                no: number - 1,
                ..spec
            })
            || (!part.arch.is_empty() && part.arch != info.arch)
        {
            return Err(format!("Часть {number} из {count} не соответствует набору GGUF. Проверьте имена и метаданные частей."));
        }
        info.weights = info.weights.zip(part.weights).and_then(|(mut a, b)| {
            a.combine(b)?;
            Some(a)
        });
        info.size = info
            .size
            .checked_add(part.size)
            .ok_or("Слишком большой набор GGUF")?;
        info.tensors = info
            .tensors
            .checked_add(part.tensors)
            .ok_or("Некорректное число тензоров GGUF")?;
    }
    if info.tensors != spec.tensors {
        return Err("Сумма тензоров в частях GGUF не соответствует split.tensors.count".into());
    }
    Ok(info)
}

// Only successful automatic scans populate this process-local cache. Each
// lookup checks every member with a new handle, including on a cache hit.
const MAX_WATCH_MODELS: usize = 2048;
const MAX_CACHED_PARTS: usize = 128;
struct FileStamp {
    path: PathBuf,
    len: u64,
    modified: u64,
    created: u64,
}
impl FileStamp {
    fn new(path: &Path, meta: &fs::Metadata) -> Self {
        Self {
            path: path.to_owned(),
            len: meta.len(),
            modified: meta.last_write_time(),
            created: meta.creation_time(),
        }
    }
    fn current(&self) -> bool {
        open_gguf(&self.path, true).is_ok_and(|(_, meta)| {
            meta.len() == self.len
                && meta.last_write_time() == self.modified
                && meta.creation_time() == self.created
        })
    }
}
struct WatchEntry {
    members: Vec<FileStamp>,
    info: Info,
}
static WATCH_CACHE: LazyLock<Mutex<HashMap<PathBuf, Arc<WatchEntry>>>> =
    LazyLock::new(Default::default);

fn inspect_watched(path: &Path) -> Result<Info> {
    let key = first_path(path);
    // Take the Arc in a separate statement so the mutex is released before
    // any filesystem work, including metadata checks.
    let cached = lock(&WATCH_CACHE).get(&key).cloned();
    if let Some(entry) = cached {
        if entry.members.iter().all(FileStamp::current) {
            return Ok(entry.info.clone());
        }
        lock(&WATCH_CACHE).remove(&key);
    }
    let mut members = Vec::new();
    let info = inspect_using(path, |member| {
        let (f, meta) = open_gguf(member, true)?;
        let parsed = Header(BufReader::new(f)).metadata(meta.len())?;
        if members.len() < MAX_CACHED_PARTS {
            members.push(FileStamp::new(member, &meta));
        }
        Ok(parsed)
    })?;
    if members.len() as u64 == info.split.map_or(1, |s| s.count) {
        let entry = Arc::new(WatchEntry {
            members,
            info: info.clone(),
        });
        let mut cache = lock(&WATCH_CACHE);
        if cache.len() >= MAX_WATCH_MODELS {
            if let Some(old) = cache.keys().next().cloned() {
                cache.remove(&old);
            }
        }
        cache.insert(key, entry);
    }
    Ok(info)
}
fn name(path: &Path) -> String {
    if let Some((base, _, _)) = split_name(path) {
        return base.replace(',', "_");
    }
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(',', "_")
}
fn describe(path: &Path, info: &Info, ctx: u64) -> Value {
    let overhead = info
        .kv_bytes
        .map(|n| n.saturating_mul(ctx).saturating_add(384 * MIB));
    json!({"path":first_path(path), "name":name(path), "size":info.size,
           "parts":info.split.map_or(1,|s|s.count),"tensors":info.tensors,
           "estimate":info.size.saturating_add(overhead.unwrap_or(384*MIB)),
           "contextMax":info.context, "totalLayers":info.layers.map(|n| n+1)})
}
// Positive signed --ctx-size, leaving room for the server's 256-token alignment.
const MAX_CONTEXT: u64 = (i32::MAX as u64 / 256) * 256;
fn context(input: &Value) -> u64 {
    input["context"]
        .as_u64()
        .unwrap_or(4096)
        .clamp(1, MAX_CONTEXT)
}
fn model_path(input: &Value) -> Result<PathBuf> {
    input["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or("Сначала выберите файл GGUF".into())
}
fn scan(dir: PathBuf, input: Value) -> Json {
    let mut models = vec![];
    let mut rejected = vec![];
    let ctx = context(&input);
    let watch = input["watch"].as_bool().unwrap_or(false);
    if let Ok(path) = model_path(&input) {
        let info = inspect_uncached(&path, watch)?;
        return Ok(json!({"dir":path.parent(),"models":[describe(&path,&info,ctx)]}));
    }
    let root = match input["dir"].as_str().filter(|s| !s.is_empty()) {
        Some(s) => PathBuf::from(s),
        None => {
            fs::create_dir_all(&dir).map_err(io_error)?;
            dir
        }
    };
    local_path(&root)?;
    let mut pending = vec![(root.clone(), 0)];
    let mut groups = HashSet::new();
    let mut count = 0;
    while let Some((folder, depth)) = pending.pop() {
        let entries = match fs::read_dir(folder) {
            Ok(it) => it,
            Err(_) if depth > 0 => continue,
            Err(e) => return Err(io_error(e)),
        };
        for item in entries.flatten() {
            count += 1;
            if count > 100_000 || models.len() > 2000 {
                return Err("Слишком большая папка. Выберите вложенный каталог с моделями".into());
            }
            let Ok(meta) = item.metadata() else { continue };
            if meta.file_attributes() & REPARSE != 0 {
                continue;
            }
            let path = item.path();
            if meta.is_dir() && depth < 8 {
                pending.push((path, depth + 1));
            } else if meta.is_file()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("gguf"))
            {
                if split_name(&path).is_some()
                    && !groups.insert(first_path(&path).to_string_lossy().to_lowercase())
                {
                    continue;
                }
                let result = if watch {
                    inspect_watched(&path)
                } else {
                    inspect(&path)
                };
                match result {
                    Ok(info) => models.push(describe(&path, &info, ctx)),
                    Err(error) if rejected.len() < 100 => {
                        rejected.push(json!({"path":path,"error":error}))
                    }
                    _ => {}
                }
            }
        }
    }
    models.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(json!({"dir":root,"models":models,"rejected":rejected}))
}
fn estimate(input: &Value, runtime: &Path) -> Json {
    let info = inspect(&model_path(input)?)?;
    let hw = tuning::hardware(runtime)?;
    let mut result = tuning::assess(&info, &hw, input)?;
    if input["suggestAlternative"] == true && result["canOverride"] == true {
        result["alternative"] = tuning::recommend(&info, &hw, Some(context(input)))?;
    }
    Ok(result)
}

#[derive(Default)]
struct StartupLog {
    gpu_buffers: u64,
    lines: VecDeque<String>,
    layers: Option<u64>,
    progress: Option<f64>,
    finished: bool,
}

impl StartupLog {
    fn push(&mut self, line: String) {
        if self.finished {
            return;
        }
        if let Some((label, amount)) = line.split_once("buffer size =") {
            if label.split_whitespace().any(|token| token == "CUDA0") {
                if let Some(mib) = amount
                    .trim()
                    .strip_suffix(" MiB")
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    self.gpu_buffers = self.gpu_buffers.saturating_add((mib * MIB as f64) as u64);
                }
            }
        }
        if let Some((_, tail)) = line.split_once("offloaded ") {
            if let Some((count, _)) = tail.split_once('/') {
                self.layers = count.trim().parse().ok().or(self.layers);
            }
        }
        if line.contains("load") {
            if let Some((_, tail)) = line.split_once("progress = ") {
                if let Some(token) = tail.split_whitespace().next() {
                    if let Ok(value) = token.trim_end_matches('%').parse::<f64>() {
                        let scale = if token.ends_with('%') { 1.0 } else { 100.0 };
                        self.progress = Some((value * scale).clamp(0.0, 100.0));
                    }
                }
            }
        }
        if self.lines.len() == 60 {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

struct Runtime {
    child: Child,
    _job: OwnedHandle,
    token: String,
    url: String,
    path: PathBuf,
    backend: String,
    profile: Value,
    ctx: u64,
    started: Instant,
    load_ms: Option<u64>,
    log: Arc<Mutex<StartupLog>>,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[derive(Default)]
struct Controller {
    generation: u64,
    server: Option<Runtime>,
    error: Option<String>,
    last_log: VecDeque<String>,
}
impl Controller {
    fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.server.take();
        self.error = None;
        self.last_log.clear();
    }
    fn fail(&mut self, reason: String) {
        if let Some(server) = self.server.take() {
            self.last_log = lock(&server.log).lines.clone();
        }
        self.error = Some(reason);
    }
    fn check(&mut self) {
        if let Some(server) = self.server.as_mut() {
            match server.child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => self.fail(format!(
                    "llama.cpp завершил работу ({status}). Проверьте модель и параметры памяти."
                )),
                Err(e) => self.fail(format!("Не удалось проверить процесс llama.cpp: {e}")),
            }
        }
    }
    fn status(&mut self) -> Value {
        self.check();
        if let Some(s) = &self.server {
            let log = lock(&s.log);
            let ready = s.load_ms.is_some();
            return json!({
                "state": if ready {"ready"} else {"loading"},
                "model": name(&s.path), "path":s.path, "pid":s.child.id(), "backend":s.backend,
                "profile":s.profile,"gpuBuffers":log.gpu_buffers,"context":s.ctx, "error":null, "log":log.lines, "loadMs":s.load_ms,
                "layers":if s.backend=="cpu" { Some(0) } else {log.layers},
                "progress":if ready {Some(100.)} else {log.progress}
            });
        }
        json!({"state":if self.error.is_some() {"error"} else {"idle"}, "model":null,"path":null,"pid":null,
               "backend":null,"context":null,"error":self.error,"log":self.last_log,"loadMs":null,"layers":null,"progress":null})
    }
}
static ENGINE: LazyLock<Mutex<Controller>> = LazyLock::new(Default::default);
static DOWNLOAD: Mutex<Option<Arc<tokio::sync::Notify>>> = Mutex::new(None);
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn connection() -> Result<(String, String, u64)> {
    let mut engine = lock(&ENGINE);
    engine.check();
    if let Some(server) = &engine.server {
        if server.load_ms.is_some() {
            return Ok((
                format!("{}/v1", server.url),
                server.token.clone(),
                server.ctx,
            ));
        }
        return Err("Модель загружается. Дождитесь готовности.".into());
    }
    Err(engine
        .error
        .clone()
        .unwrap_or_else(|| "Сначала загрузите модель GGUF".into()))
}

pub fn cancel_download() {
    catalog::pause_all();
    if let Some(cancel) = &*lock(&DOWNLOAD) {
        cancel.notify_one()
    }
}
pub fn shutdown() {
    cancel_download();
    lock(&ENGINE).stop()
}

// The job handle is owned only by Black Core. Windows kills the entire job on
// last-handle close even when the parent crashes or is forcibly terminated.
fn attach_job(child: &Child) -> Result<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err("Не удалось создать группу процесса llama.cpp".into());
        }
        let owned = OwnedHandle::from_raw_handle(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(job, child.as_raw_handle()) == 0
        {
            return Err(format!(
                "Не удалось привязать процесс llama.cpp: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(owned)
    }
}

fn launch(folder: &Path, path: &Path, backend: &str, input: &Value) -> Result<Runtime> {
    let dir = folder.join(backend);
    let exe = dir.join("llama-server.exe");
    if !exe.is_file() {
        return Err(format!("Компонент llama.cpp ({backend}) не установлен"));
    }
    let token = Uuid::new_v4().simple().to_string();
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|s| s.local_addr())
        .map_err(|e| format!("Нет свободного локального порта: {e}"))?
        .port();
    let mut cmd = Command::new(exe);
    cmd.current_dir(&dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env_clear();
    for key in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "PROGRAMDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    if let Some(windows) = std::env::var_os("SystemRoot") {
        cmd.env("PATH", PathBuf::from(windows).join("System32"));
    }
    let ctx = context(input);
    cmd.env("LLAMA_API_KEY", &token)
        .args(["--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .args([
            "--offline",
            "--no-ui",
            "--no-agent",
            "--no-slots",
            "--no-mmproj",
            "--cache-ram",
            "0",
            "--log-colors",
            "off",
            "--parallel",
            "1",
            "--ctx-size",
        ])
        .arg(ctx.to_string())
        .arg("--alias")
        .arg(name(path))
        .arg("--model")
        .arg(path);
    // This server caps its chat slot at the GGUF training length, even when
    // --ctx-size has allocated a larger KV cache. Only an explicitly confirmed
    // extension can change the in-memory metadata for this child process.
    if let Some(original) = input["contextMax"].as_u64().filter(|&n| n > 0 && ctx > n) {
        let arch = input["arch"].as_str().ok_or("Нет архитектуры GGUF")?;
        cmd.arg("--override-kv")
            .arg(format!("{arch}.context_length=int:{ctx}"));
        if matches!(arch, "llama" | "qwen2" | "qwen3" | "qwen3moe") {
            cmd.args(["--rope-scaling", "linear", "--rope-scale"])
                .arg((ctx as f64 / original as f64).to_string());
        }
    }
    if let Some(n) = input["threads"].as_u64().filter(|n| *n != 0) {
        cmd.arg("--threads").arg(n.min(256).to_string());
    }
    cmd.args(["--fit", "off", "--gpu-layers"])
        .arg(input["layers"].as_u64().unwrap_or(0).to_string());
    if backend == "cuda" {
        cmd.args(["--device", "CUDA0", "--verbosity", "4"]);
    } else {
        cmd.args(["--device", "none"]);
    }
    let started = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Ошибка запуска llama.cpp ({backend}): {e}"))?;
    let job = attach_job(&child).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })?;
    let log = Arc::new(Mutex::new(StartupLog::default()));
    if let Some(stderr) = child.stderr.take() {
        let sink = log.clone();
        let secret = token.clone();
        std::thread::spawn(move || {
            // Delimit both line endings used by llama.cpp's progress display.
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            while let Ok(buf) = reader.fill_buf() {
                if buf.is_empty() {
                    break;
                }
                let size = buf.len();
                for &b in buf {
                    if matches!(b, 10 | 13) {
                        if !line.is_empty() {
                            let msg = String::from_utf8_lossy(&line).replace(&secret, "***");
                            if !msg.contains("request: GET /health")
                                && !msg.contains("request: GET /v1/models")
                            {
                                lock(&sink).push(msg);
                            }
                            line.clear();
                        }
                    } else if line.len() < 1024 {
                        line.push(b)
                    }
                }
                reader.consume(size);
            }
        });
    }
    Ok(Runtime {
        child,
        _job: job,
        token,
        url: format!("http://127.0.0.1:{port}"),
        path: path.into(),
        backend: backend.into(),
        profile: json!({"backend":input["backend"],"layers":input["layers"],"threads":input["threads"],"context":ctx}),
        ctx,
        started,
        load_ms: None,
        log,
    })
}

async fn load_progress(id: u64) {
    crate::tls_init();
    let Ok(client) = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .read_timeout(Duration::from_secs(15))
        .build()
    else {
        return;
    };
    loop {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (url, token, log) = {
            let ctl = lock(&ENGINE);
            let Some(server) = &ctl.server else { return };
            if ctl.generation != id || server.load_ms.is_some() {
                return;
            }
            (server.url.clone(), server.token.clone(), server.log.clone())
        };
        let Ok(mut response) = client
            .get(format!("{url}/models/sse"))
            .bearer_auth(token)
            .send()
            .await
        else {
            continue;
        };
        if !response.status().is_success() {
            return;
        }
        let mut line = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            for byte in chunk {
                if byte != 10 {
                    if line.len() > 128 * 1024 {
                        return;
                    }
                    line.push(byte);
                } else {
                    if let Some(data) = line.strip_prefix(b"data:") {
                        if let Ok(msg) = serde_json::from_slice::<Value>(data) {
                            if let Some(value) =
                                msg.pointer("/data/progress/value").and_then(Value::as_f64)
                            {
                                lock(&log).progress = Some(value.clamp(0., 1.) * 100.);
                            }
                        }
                    }
                    line.clear();
                }
            }
        }
        return;
    }
}

async fn ready(id: u64) -> Result<()> {
    crate::tls_init();
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| "Не удалось создать локальный HTTP-клиент")?;
    loop {
        tokio::time::sleep(Duration::from_millis(170)).await;
        let (url, token, model) = {
            let mut ctl = lock(&ENGINE);
            if ctl.generation != id {
                return Err("Загрузка отменена".into());
            }
            ctl.check();
            let s = ctl
                .server
                .as_ref()
                .ok_or_else(|| ctl.error.clone().unwrap_or("Модель выгружена".into()))?;
            if s.started.elapsed() > Duration::from_secs(300) {
                return Err("Превышено время запуска модели".into());
            }
            (s.url.clone(), s.token.clone(), name(&s.path))
        };
        let Ok(res) = client.get(format!("{url}/health")).send().await else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let Ok(res) = client
            .get(format!("{url}/v1/models"))
            .bearer_auth(&token)
            .send()
            .await
        else {
            continue;
        };
        if !res.status().is_success() {
            return Err(format!(
                "Ошибка доступа к локальной модели: HTTP {}",
                res.status()
            ));
        }
        let models = res
            .json::<Value>()
            .await
            .map_err(|_| "Неверный список моделей llama.cpp")?;
        if models["data"][0]["id"].as_str() != Some(model.as_str()) {
            return Err("llama.cpp сообщил другое имя модели".into());
        }
        // With --parallel 1, n_ctx is the actual per-chat allocation, including
        // any alignment performed by the packaged server. Keep the requested
        // number separately in the profile.
        let props = client
            .get(format!("{url}/props"))
            .bearer_auth(&token)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| "Не удалось проверить размер контекста llama.cpp.")?
            .json::<Value>()
            .await
            .map_err(|_| "Не удалось прочитать параметры llama.cpp.")?;
        let actual = props["default_generation_settings"]["n_ctx"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("Движок не сообщил размер контекста.")?;
        let mut ctl = lock(&ENGINE);
        if ctl.generation != id {
            return Err("Загрузка отменена".into());
        }
        let s = ctl.server.as_mut().ok_or("Модель выгружена")?;
        if actual < s.ctx {
            return Err(format!(
                "Запрошено {} токенов, но движок выделил {actual}. Проверьте настройки модели.",
                s.ctx
            ));
        }
        s.ctx = actual;
        lock(&s.log).finished = true;
        if s.backend == "cuda" && lock(&s.log).layers != s.profile["layers"].as_u64() {
            return Err("llama.cpp не подтвердил запрошенное число слоёв на GPU. Уменьшите число слоёв или выберите CPU.".into());
        }
        s.load_ms = Some(s.started.elapsed().as_millis() as u64);
        return Ok(());
    }
}

async fn load(runtime: PathBuf, mut input: Value) -> Json {
    let path = first_path(&model_path(&input)?);
    let previous = lock(&ENGINE).generation;
    let (runtime, plan) = tokio::task::spawn_blocking(move || {
        let checked = estimate(&input, &runtime)?;
        if !tuning::approved(&checked, &input) {
            return Err(checked["warning"]
                .as_str()
                .unwrap_or("Недостаточно памяти")
                .to_string());
        }
        // Do not accept metadata or override keys from the webview.
        input["contextMax"] = checked["contextMax"].clone();
        input["arch"] = checked["arch"].clone();
        if input["contextMax"]
            .as_u64()
            .is_some_and(|n| context(&input) > n)
        {
            let arch = input["arch"].as_str().unwrap_or_default();
            if arch.is_empty()
                || arch.len() > 64
                || !arch
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            {
                return Err(
                    "Для этой архитектуры GGUF экспериментальное расширение окна недоступно."
                        .into(),
                );
            }
        }
        input["backend"] = checked["backend"].clone();
        input["layers"] = checked["layers"].clone();
        Ok((runtime, input))
    })
    .await
    .map_err(|_| "Ошибка чтения заголовка GGUF")??;
    let backend = if plan["backend"] == "cpu" {
        "cpu"
    } else {
        "cuda"
    };
    let id = {
        let mut ctl = lock(&ENGINE);
        if ctl.generation != previous {
            return Err("Загрузка отменена".into());
        }
        crate::providers::check_idle()?;
        ctl.stop();
        match launch(&runtime, &path, backend, &plan) {
            Ok(server) => ctl.server = Some(server),
            Err(e) => {
                ctl.fail(e.clone());
                return Err(e);
            }
        }
        ctl.generation
    };
    let tracker = tokio::spawn(load_progress(id));
    let result = ready(id).await;
    tracker.abort();
    let mut ctl = lock(&ENGINE);
    if ctl.generation != id {
        return Err("Загрузка отменена".into());
    }
    if let Err(e) = result {
        ctl.fail(e.clone());
        return Err(e);
    }
    Ok(ctl.status())
}

// Each HTTPS redirect is validated separately. Resolve once and connect only
// to those addresses so a DNS change cannot redirect a download to the LAN.
fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_multicast()
                || matches!(
                    v.octets(),
                    [0 | 240..=255, ..] | [100, 64..=127, ..] | [198, 18..=19, ..] | [192, 0, 0, _]
                ))
        }
        IpAddr::V6(v) => {
            matches!(v.segments(), [0x2000..=0x3fff, ..])
                && !matches!(v.segments(), [0x2001, 0 | 0xdb8, ..] | [0x2002, ..])
        }
    }
}
fn validate_url(url: &Url) -> Result<()> {
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
    {
        return Err("Для загрузки нужна публичная ссылка HTTPS без логина и пароля".into());
    }
    Ok(())
}
fn verify_range(header: &str, offset: u64, total: Option<u64>) -> bool {
    let Some((span, length)) = header
        .strip_prefix("bytes ")
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    let Some((start, end)) = span.split_once('-') else {
        return false;
    };
    let (Ok(first), Ok(last), Ok(size)) = (
        start.parse::<u64>(),
        end.parse::<u64>(),
        length.parse::<u64>(),
    ) else {
        return false;
    };
    first == offset
        && last >= first
        && last.checked_add(1) == Some(size)
        && size <= MAX_FILE
        && total.is_none_or(|n| n == size)
}
async fn fetch_public(
    mut url: Url,
    offset: u64,
    total: Option<u64>,
    etag: Option<&str>,
) -> Result<reqwest::Response> {
    for _ in 0..8 {
        if crate::app::is_offline() {
            return Err("Скачивание остановлено в автономном режиме".into());
        }
        validate_url(&url)?;
        let host = url.host_str().unwrap_or_default();
        let addresses = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::net::lookup_host((host, 443)),
        )
        .await
        .map_err(|_| "Превышено время поиска сервера")?
        .map_err(|_| "Не удалось найти сервер")?
        .collect::<Vec<_>>();
        if addresses.is_empty() || addresses.iter().any(|a| !public_address(a.ip())) {
            return Err("Скачивание с локальных адресов запрещено".into());
        }
        crate::tls_init();
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .resolve_to_addrs(host, &addresses)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(25))
            .read_timeout(Duration::from_secs(75))
            .build()
            .map_err(|_| "Не удалось создать клиент загрузки")?;
        let mut get = client.get(url.clone());
        if offset > 0 {
            get = get.header("range", format!("bytes={offset}-"));
            if let Some(tag) = etag {
                get = get.header("if-range", tag);
            }
        }
        let response = get
            .send()
            .await
            .map_err(|_| "Не удалось получить файл. Проверьте ссылку и подключение к интернету.")?;
        if response.status().is_redirection() {
            url = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| url.join(s).ok())
                .ok_or("Сервер прислал неверную ссылку")?;
            continue;
        }
        if offset > 0 {
            let range = response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
                || !verify_range(range, offset, total)
            {
                return Err("Сервер не поддерживает докачку или модель изменилась".into());
            }
        } else if response.status() != reqwest::StatusCode::OK {
            return Err(format!("Сервер вернул HTTP {}", response.status()));
        }
        return Ok(response);
    }
    Err("Слишком много перенаправлений при загрузке файла".into())
}
struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
struct DownloadGuard;
impl Drop for DownloadGuard {
    fn drop(&mut self) {
        lock(&DOWNLOAD).take();
    }
}

async fn download(app: &tauri::AppHandle, folder: PathBuf, input: Value) -> Json {
    let url = Url::parse(input["url"].as_str().unwrap_or("").trim())
        .map_err(|_| "Проверьте ссылку на файл GGUF")?;
    validate_url(&url)?;
    let filename = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or_default()
        .to_owned();
    if filename.len() > 180
        || filename.len() < 6
        || !filename.to_ascii_lowercase().ends_with(".gguf")
        || filename.starts_with('.')
        || !filename
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.%+".contains(&c))
    {
        return Err("Укажите прямую ссылку на файл с расширением .gguf".into());
    }
    if split_name(Path::new(&filename)).is_some() {
        return Err("Скачайте все части GGUF в одну папку и импортируйте её целиком".into());
    }
    let sha = input["sha256"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !sha.is_empty() && (sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err("SHA-256 должен содержать 64 шестнадцатеричные цифры".into());
    }
    fs::create_dir_all(&folder).map_err(io_error)?;
    local_path(&folder)?;
    let dest = folder.join(&filename);
    if dest.exists() {
        return Err("Такая модель уже есть в библиотеке".into());
    }
    let mut response = fetch_public(url.clone(), 0, None, None).await?;
    let total = response.content_length();
    let etag = response
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.starts_with('"') && v.ends_with('"'))
        .map(str::to_owned);
    if total.is_some_and(|n| !(24..=MAX_FILE).contains(&n)) {
        return Err("Недопустимый размер файла модели".into());
    }
    let partial = TempFile(folder.join(format!("download-{}.part", Uuid::new_v4())));
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&partial.0)
        .await
        .map_err(io_error)?;
    let mut count = 0u64;
    let mut digest = Sha256::new();
    let mut sent = Instant::now();
    let mut leading = Vec::new();
    let emit = |n: u64| {
        let _ = app.emit(
            "engine-progress",
            json!({"name":filename,"bytes":n,"total":total}),
        );
    };
    emit(0);
    let mut retries = 0;
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) if total.is_none_or(|n| count == n) => break,
            _ if retries < 4 && (count == 0 || !sha.is_empty() || etag.is_some()) => {
                retries += 1;
                tokio::time::sleep(Duration::from_secs(retries * 2)).await;
                response = fetch_public(url.clone(), count, total, etag.as_deref()).await?;
                continue;
            }
            _ => return Err("Соединение прервано во время скачивания модели".into()),
        };
        count += chunk.len() as u64;
        if count > MAX_FILE {
            return Err("Файл превышает лимит 512 ГиБ".into());
        }
        if leading.len() < 4 {
            leading.extend_from_slice(&chunk[..(4 - leading.len()).min(chunk.len())]);
            if !b"GGUF".starts_with(&leading) {
                return Err(
                    "Сервер вернул файл другого формата. Проверьте прямую ссылку на GGUF.".into(),
                );
            }
        }
        digest.update(&chunk);
        file.write_all(&chunk).await.map_err(io_error)?;
        if sent.elapsed() > Duration::from_millis(220) {
            emit(count);
            sent = Instant::now();
        }
    }
    file.flush().await.map_err(io_error)?;
    file.sync_all().await.map_err(io_error)?;
    drop(file);
    if total.is_some_and(|n| n != count) {
        return Err("Скачан неполный файл модели".into());
    }
    let actual = format!("{:x}", digest.finalize());
    if !sha.is_empty() && sha != actual {
        return Err("Контрольная сумма SHA-256 не совпадает. Файл отклонён.".into());
    }
    let inspect_path = partial.0.clone();
    let info = tokio::task::spawn_blocking(move || {
        Header(BufReader::new(File::open(inspect_path).map_err(io_error)?)).metadata(count)
    })
    .await
    .map_err(|_| "Не удалось проверить файл GGUF")??;
    if info.split.is_some() {
        return Err("Скачайте все части GGUF в одну папку и импортируйте её целиком".into());
    }
    // On Windows hard_link cannot overwrite an existing destination.
    fs::hard_link(&partial.0, &dest).map_err(io_error)?;
    emit(count);
    let mut result = describe(&dest, &info, context(&input));
    result["sha256"] = json!(actual);
    Ok(result)
}

fn open_library_folder(dir: PathBuf) -> Json {
    local_path(dir.parent().ok_or("Недоступна папка приложения")?)?;
    fs::create_dir_all(&dir).map_err(io_error)?;
    local_path(&dir)?;
    if !dir.is_dir() {
        return Err("Папка моделей недоступна".into());
    }
    let mut windows = [0u16; 32768];
    let n =
        unsafe { GetSystemWindowsDirectoryW(windows.as_mut_ptr(), windows.len() as u32) } as usize;
    if n == 0 || n >= windows.len() {
        return Err("Не удалось определить системную папку Windows".into());
    }
    let explorer = PathBuf::from(std::ffi::OsString::from_wide(&windows[..n])).join("explorer.exe");
    if !explorer.is_absolute() || !explorer.is_file() {
        return Err("Не найден Проводник Windows".into());
    }
    Command::new(explorer)
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("Не удалось открыть папку моделей: {e}"))?;
    Ok(json!(dir))
}

pub async fn call(app: &tauri::AppHandle, op: &str, data: Value, offline: bool) -> Json {
    let library = || {
        app.path()
            .app_local_data_dir()
            .map(|dir| dir.join("models"))
            .map_err(|_| "Недоступна папка моделей")
    };
    match op {
        op if op.starts_with("engine.catalog.") => {
            catalog::call(app, op, data, library()?, offline).await
        }
        "engine.status" => Ok(lock(&ENGINE).status()),
        "engine.unload" => {
            let before = crate::monitor::sample();
            let (mut status, stopped, resident) = {
                let mut ctl = lock(&ENGINE);
                crate::providers::check_idle()?;
                let mut stopped = None;
                let mut resident = None;
                if let Some(server) = ctl.server.as_mut() {
                    let child = &mut server.child;
                    if data["pid"]
                        .as_u64()
                        .is_some_and(|id| id != child.id() as u64)
                    {
                        return Err("Модель уже сменилась. Выгрузка отменена.".into());
                    }
                    resident = crate::monitor::working_set(child.id());
                    if child.try_wait().map_err(io_error)?.is_none() {
                        child.kill().map_err(io_error)?;
                    }
                    child.wait().map_err(io_error)?;
                    stopped = Some(child.id());
                }
                ctl.stop();
                (ctl.status(), stopped, resident)
            };
            if let Some(pid) = stopped {
                tokio::time::sleep(std::time::Duration::from_millis(330)).await;
                let after = crate::monitor::sample();
                status["released"] = json!({"pid":pid,"resident":resident,
                    "ramBefore":before["ram"],"ramAfter":after["ram"],
                    "vramBefore":before["vram"],"vramAfter":after["vram"]});
            }
            Ok(status)
        }
        "engine.cancel" => {
            cancel_download();
            Ok(Value::Null)
        }
        "engine.openFolder" => {
            let dir = library()?;
            tokio::task::spawn_blocking(move || open_library_folder(dir))
                .await
                .map_err(|_| "Не удалось открыть папку моделей")?
        }
        "engine.scan" => {
            let dir = library()?;
            tokio::task::spawn_blocking(move || scan(dir, data))
                .await
                .map_err(|_| "Не удалось найти файлы моделей")?
        }
        "engine.load" | "engine.estimate" | "engine.recommend" => {
            let runtime = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime")
            } else {
                app.path()
                    .resource_dir()
                    .map_err(|_| "Не найдена папка ресурсов приложения")?
                    .join("runtime")
            };
            if op == "engine.load" {
                return load(runtime, data).await;
            }
            let recommend = op == "engine.recommend";
            tokio::task::spawn_blocking(move || {
                if recommend {
                    let info = inspect(&model_path(&data)?)?;
                    tuning::recommend(
                        &info,
                        &tuning::hardware(&runtime)?,
                        data["context"].as_u64(),
                    )
                } else {
                    estimate(&data, &runtime)
                }
            })
            .await
            .map_err(|_| "Не удалось оценить объём памяти")?
        }
        "engine.webFile" => web::read(&data, offline).await,
        "engine.cancelWeb" => {
            cancel_web();
            Ok(Value::Null)
        }
        "engine.download" => {
            if offline {
                return Err("В автономном режиме скачивание моделей отключено".into());
            }
            let signal = Arc::new(tokio::sync::Notify::new());
            {
                let mut active = lock(&DOWNLOAD);
                if active.is_some() {
                    return Err("Дождитесь окончания текущей загрузки".into());
                }
                *active = Some(signal.clone());
            }
            let _guard = DownloadGuard;
            if crate::app::is_offline() {
                return Err("Скачивание остановлено в автономном режиме".into());
            }
            tokio::select! {
                biased;
                _=signal.notified()=>Err("Скачивание отменено".into()),
                result=download(app,library()?,data)=>result,
            }
        }
        _ => Err("Неизвестная команда локальной модели".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn download_boundary() {
        assert!(verify_range("bytes 100-199/200", 100, Some(200)));
        assert!(!verify_range("bytes 0-199/200", 100, Some(200)));
        assert!(!verify_range("bytes 100-198/199", 100, Some(200)));
        assert!(!verify_range("bytes 100-18446744073709551615/0", 100, None));
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.1.1.1",
            "100.64.5.1",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "fd00:1:2::1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        for link in [
            "http://localhost/a.gguf",
            "file:///c:/a.gguf",
            "https://user:pw@example.org/a.gguf",
            "https://example.org:8080/a.gguf",
        ] {
            assert!(validate_url(&Url::parse(link).unwrap()).is_err());
        }
        assert!(
            validate_url(&Url::parse("https://huggingface.co/model/file.gguf").unwrap()).is_ok()
        );
        assert!(local_path(Path::new(r"\\server\share\model.gguf")).is_err());
    }

    #[test]
    fn moved_model_is_reported() {
        let missing =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("{}.gguf", Uuid::new_v4()));
        assert!(inspect(&missing)
            .err()
            .unwrap()
            .contains("Выберите файл GGUF заново"));
    }

    fn shard_bytes(no: u16, count: u16, tensors: u64, total: u32) -> Vec<u8> {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(tensors.to_le_bytes());
        bytes.extend(if no == 0 { 4u64 } else { 3u64 }.to_le_bytes());
        let mut field = |key: &str, kind: u32, value: &[u8]| {
            bytes.extend((key.len() as u64).to_le_bytes());
            bytes.extend(key.as_bytes());
            bytes.extend(kind.to_le_bytes());
            if kind == 8 {
                bytes.extend((value.len() as u64).to_le_bytes());
            }
            bytes.extend_from_slice(value);
        };
        if no == 0 {
            field("general.architecture", 8, b"test");
        }
        field("split.no", 2, &no.to_le_bytes());
        field("split.count", 2, &count.to_le_bytes());
        field("split.tensors.count", 5, &total.to_le_bytes());
        bytes.extend([0; 256]);
        bytes
    }

    #[test]
    fn watch_rechecks_parts_and_excludes_writers() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("watch-{}", Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        let first = folder.join("test-00001-of-00002.gguf");
        let last = folder.join("test-00002-of-00002.gguf");
        let watch = || {
            scan(folder.clone(), json!({"watch":true})).unwrap()["models"]
                .as_array()
                .unwrap()
                .clone()
        };
        let a = shard_bytes(0, 2, 3, 4);
        let b = shard_bytes(1, 2, 1, 4);
        fs::write(&first, &a).unwrap();
        assert!(watch().is_empty());
        assert!(!lock(&WATCH_CACHE).contains_key(&first));
        fs::write(&last, &b).unwrap();
        let initial = watch();
        assert_eq!(initial.len(), 1);
        let entry = lock(&WATCH_CACHE)[&first].clone();
        assert_eq!(watch(), initial);
        assert!(Arc::ptr_eq(&entry, &lock(&WATCH_CACHE)[&first]));
        let writer = File::options().write(true).open(&last).unwrap();
        assert!(scan(folder.clone(), json!({"watch":true,"path":first})).is_err());
        assert!(watch().is_empty());
        assert!(!lock(&WATCH_CACHE).contains_key(&first));
        drop(writer);
        assert_eq!(watch(), initial);

        // A same-size edit to any member must invalidate the entire group.
        fs::write(&last, shard_bytes(1, 2, 1, 5)).unwrap();
        File::options()
            .write(true)
            .open(&last)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
        assert!(watch().is_empty());
        fs::write(&last, &b).unwrap();
        assert_eq!(watch(), initial);
        let mut larger = b.clone();
        larger.push(0);
        fs::write(&last, &larger).unwrap();
        assert_eq!(watch()[0]["size"], a.len() + larger.len());
        fs::remove_file(&last).unwrap();
        assert!(watch().is_empty());
        assert!(!lock(&WATCH_CACHE).contains_key(&first));
        fs::remove_file(&first).unwrap();

        let single = folder.join("single-00001-of-00001.gguf");
        fs::write(&single, shard_bytes(0, 1, 1, 1)).unwrap();
        assert!(split_name(&single).is_none());
        let models = watch();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["parts"], 1);
        assert_eq!(models[0]["path"], json!(single));
        lock(&WATCH_CACHE).remove(&single);
        fs::remove_file(&single).unwrap();
        fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn split_set_is_one_model_and_revalidated() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("shards-{}", Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        let first = folder.join("Модель-A-00001-of-00002.gguf");
        let second = folder.join("Модель-A-00002-of-00002.gguf");
        assert_eq!(first_path(&second), first);
        assert!(split_name(Path::new("x-01-of-02.gguf")).is_none());
        let a = shard_bytes(0, 2, 3, 4);
        let b = shard_bytes(1, 2, 1, 4);
        fs::write(&second, &b).unwrap();
        assert!(inspect(&second).is_err());
        let missing = scan(folder.clone(), json!({})).unwrap();
        assert!(missing["models"].as_array().unwrap().is_empty());
        assert_eq!(missing["rejected"].as_array().unwrap().len(), 1);
        fs::write(&first, &a).unwrap();
        let directory = scan(folder.clone(), json!({})).unwrap();
        let manual = scan(folder.clone(), json!({"path":second})).unwrap();
        assert_eq!(directory["models"], manual["models"]);
        assert_eq!(directory["models"].as_array().unwrap().len(), 1);
        let model = &directory["models"][0];
        assert_eq!(model["path"], json!(first));
        assert_eq!(model["name"], "Модель-A");
        assert_eq!(model["size"], a.len() + b.len());
        assert_eq!(model["tensors"], 4);
        assert_eq!(model["parts"], 2);
        for invalid in [
            shard_bytes(0, 2, 1, 4),
            shard_bytes(1, 3, 1, 4),
            shard_bytes(1, 2, 2, 4),
            shard_bytes(1, 2, 1, 5),
        ] {
            fs::write(&second, invalid).unwrap();
            assert!(inspect(&first).is_err());
        }
        fs::remove_file(&second).unwrap();
        assert!(inspect(&first).is_err());
        fs::remove_file(&first).unwrap();
        fs::remove_dir(&folder).unwrap();
    }

    #[test]
    #[ignore = "Requires a split model in .local/models, reads metadata only"]
    fn real_split_inventory() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(".local/models");
        let directory = scan(root.clone(), json!({})).unwrap();
        let sample = directory["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["parts"].as_u64().unwrap() > 1)
            .expect("Place a complete split GGUF in .local/models");
        let first = Path::new(sample["path"].as_str().unwrap());
        let (base, index, count) = split_name(first).unwrap();
        assert_eq!(index, 1);
        let second = shard_path(first, base, 2, count);
        let bytes: u64 = (1..=count)
            .map(|n| {
                fs::metadata(shard_path(first, base, n, count))
                    .unwrap()
                    .len()
            })
            .sum();
        let from_part = scan(root.clone(), json!({"path":second})).unwrap();
        let model = &from_part["models"][0];
        assert_eq!(model["path"], json!(first));
        assert_eq!(model["parts"], count);
        assert_eq!(model["size"], bytes);
        assert!(model["tensors"].as_u64().unwrap() > 0);
        let matches = directory["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["path"] == model["path"])
            .collect::<Vec<_>>();
        assert_eq!(matches, vec![model]);
        eprintln!(
            "GGUF, только метаданные. Импорт через часть 2 и сканирование папки совпадают: {model}"
        );
    }

    #[test]
    fn metadata_limits_and_memory() {
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(1u64.to_le_bytes());
        bytes.extend(6u64.to_le_bytes());
        let mut put = |key: &str, val: u32| {
            bytes.extend((key.len() as u64).to_le_bytes());
            bytes.extend(key.as_bytes());
            if key == "general.architecture" {
                bytes.extend(8u32.to_le_bytes());
                bytes.extend(4u64.to_le_bytes());
                bytes.extend(b"arch");
            } else {
                bytes.extend(4u32.to_le_bytes());
                bytes.extend(val.to_le_bytes());
            }
        };
        put("general.architecture", 0);
        put("arch.context_length", 8192);
        put("arch.block_count", 20);
        put("arch.embedding_length", 2048);
        put("arch.attention.head_count", 16);
        put("arch.attention.head_count_kv", 4);
        bytes.extend([0; 128]);
        let size = bytes.len() as u64;
        let info = Header(Cursor::new(&bytes)).metadata(size).unwrap();
        assert_eq!(info.kv_bytes, Some(20 * 4 * 128 * 4));
        assert_eq!(info.layers, Some(20));
        assert_eq!(info.context, Some(8192));
        assert!(Header(Cursor::new(&bytes[..100])).metadata(size).is_err());
        bytes[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(Header(Cursor::new(&bytes)).metadata(size).is_err());
        bytes[0] = 0;
        assert!(Header(Cursor::new(&bytes)).metadata(size).is_err());
    }

    #[test]
    fn bounded_process_log() {
        let mut log = StartupLog::default();
        log.push("load_tensors: offloaded 17/29 layers to GPU".into());
        log.push("load: progress = 0.42".into());
        for _ in 0..80 {
            log.push(String::from("loading"));
        }
        assert_eq!(log.layers, Some(17));
        assert_eq!(log.progress, Some(42.0));
        assert_eq!(log.lines.len(), 60);
    }

    #[tokio::test]
    #[ignore = "Uses real local GGUF weights, CPU and optional CUDA"]
    async fn live() {
        crate::tls_init();
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                shutdown();
            }
        }
        let _cleanup = Cleanup;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let folder = root.join(".local/models");
        let runtime = root.join("runtime");
        let inventory = scan(folder.clone(), json!({})).unwrap();
        let models = inventory["models"].as_array().unwrap();
        assert!(!models.is_empty(), "{inventory}");
        let mode = std::env::var("BLACK_CORE_TEST_BACKENDS").unwrap_or("cpu,mixed,gpu".into());
        let mut previous: Option<String> = None;
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let include_split = std::env::var("BLACK_CORE_TEST_SPLIT").as_deref() == Ok("1");
        let eligible: Vec<_> = models
            .iter()
            .filter(|model| include_split || model["parts"] == 1)
            .collect();
        assert!(
            !eligible.is_empty(),
            "Нет одиночных моделей для теста генерации"
        );
        for model in eligible {
            for backend in mode.split(',') {
                let mut opts =
                    json!({"path":model["path"],"context":2048,"threads":6,"backend":backend});
                if backend == "mixed" || backend == "cuda" {
                    opts["layers"] = json!(model["totalLayers"].as_u64().unwrap() / 2);
                }
                let estimate = estimate(&opts, &runtime).unwrap();
                eprintln!("{} {backend} оценка {estimate}", model["name"]);
                let status = load(runtime.clone(), opts)
                    .await
                    .unwrap_or_else(|e| panic!("{e}. {}", lock(&ENGINE).status()));
                assert_eq!(status["state"], "ready");
                assert!(status["loadMs"].is_number());
                assert_eq!(status["model"], model["name"]);
                eprintln!(
                    "{} {} загрузка {} мс, слои GPU {}, PID {}",
                    model["name"],
                    status["backend"],
                    status["loadMs"],
                    status["layers"],
                    status["pid"]
                );
                assert_eq!(status["layers"], estimate["layers"]);
                if backend != "cpu" {
                    for line in status["log"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|s| s.contains("CUDA") || s.contains("offload"))
                    {
                        eprintln!("{line}");
                    }
                    assert!(
                        status["layers"].as_u64().unwrap_or_default() > 0,
                        "{status}"
                    );
                }
                let (url, key, _) = connection().unwrap();
                assert!(url.starts_with("http://127.0.0.1:"));
                assert!(!status.to_string().contains(&key));
                if let Some(old) = previous.take() {
                    assert!(client.get(old).send().await.is_err());
                }
                let denied = client
                    .post(format!("{url}/chat/completions"))
                    .json(&json!({}))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(denied.status(), reqwest::StatusCode::UNAUTHORIZED);
                previous = Some(format!("{url}/models"));
                crate::providers::live_local(
                    url,
                    key,
                    name(Path::new(model["path"].as_str().unwrap())),
                )
                .await;
            }
        }
        shutdown();
        assert!(connection().is_err());
        assert_eq!(lock(&ENGINE).status()["state"], "idle");
        assert!(client.get(previous.unwrap()).send().await.is_err());
        eprintln!("Выгрузка завершена. Порт закрыт.");
    }
}
