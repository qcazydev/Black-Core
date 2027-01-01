use super::{failure, Res};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const MAX_FILE: u64 = 1_048_576;
const MAX_ROWS: usize = 1_000;
const MAX_SEARCH: usize = 200;
const MAX_SCAN: usize = 15_000;

pub(super) fn is_link(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn allowed(name: &str) -> bool {
    let s = name.to_lowercase();
    let stem = s.split('.').next().unwrap_or("").trim_end();
    !s.is_empty()
        && !s.ends_with([' ', '.'])
        && !s.contains([':', '/', '\\', '?', '*', '"', '<', '>', '|'])
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !s
            .as_bytes()
            .windows(2)
            .any(|s| s[0] == b'~' && s[1].is_ascii_digit())
        && !matches!(stem, "con" | "conin$" | "conout$" | "prn" | "aux" | "nul")
        && !stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

fn visible(name: &str) -> bool {
    let s = name.to_lowercase();
    allowed(name)
        && !matches!(
            s.as_str(),
            ".git"
                | ".svn"
                | ".hg"
                | "node_modules"
                | "target"
                | ".venv"
                | ".ssh"
                | ".aws"
                | ".gnupg"
                | ".codex"
                | ".agents"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | "id_rsa"
                | "id_ed25519"
        )
        && !s.starts_with(".env")
        && ![".key", ".pfx", ".p12", ".pem", ".kdbx"]
            .iter()
            .any(|ext| s.ends_with(ext))
}

pub(super) fn clean(input: &str) -> Res<String> {
    let s = input.replace('\\', "/");
    if s.len() > 4096 || s.split('/').count() > 64 || !s.split('/').all(visible) {
        return Err("Разрешён только относительный путь к доступному файлу внутри проекта.".into());
    }
    Ok(s)
}

pub(super) fn locked_directory(path: &Path) -> Res<File> {
    let handle = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(failure)?;
    let meta = handle.metadata().map_err(failure)?;
    if !meta.is_dir() || is_link(&meta) || fs::canonicalize(path).map_err(failure)? != path {
        return Err("Открывать ссылки, точки подключения и подменённые папки запрещено.".into());
    }
    Ok(handle)
}

pub(super) fn canonical_root(input: &str) -> Res<PathBuf> {
    let path = Path::new(input);
    if !path.is_absolute() || input.starts_with(['/', '\\']) || path.parent().is_none() {
        return Err("Выберите отдельную локальную папку проекта.".into());
    }
    // Учитываем и родительские junction, а не только последнюю часть пути.
    for ancestor in path.ancestors() {
        if is_link(&fs::symlink_metadata(ancestor).map_err(failure)?) {
            return Err("Выберите папку напрямую, без ссылок в её пути.".into());
        }
    }
    let root = fs::canonicalize(path).map_err(failure)?;
    locked_directory(&root)?;
    Ok(root)
}

// Пока путь используется, папки нельзя переименовать или заменить на junction.
struct Directory {
    path: PathBuf,
    _handles: Vec<File>,
}

fn directory(root: &Path, rel: &str, create: bool) -> Res<Option<Directory>> {
    let mut path = root.to_path_buf();
    let mut handles = vec![locked_directory(root)?];
    if !rel.is_empty() {
        for component in clean(rel)?.split('/') {
            path.push(component);
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                    fs::create_dir(&path).map_err(failure)?
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(failure(e)),
                Ok(_) => {}
            }
            handles.push(locked_directory(&path)?);
        }
    }
    Ok(Some(Directory {
        path,
        _handles: handles,
    }))
}

pub(super) fn validate(text: &str) -> Res<()> {
    if text.len() as u64 > MAX_FILE || text.contains('\0') {
        return Err("Поддерживаются текстовые файлы UTF-8 размером до 1 МиБ.".into());
    }
    Ok(())
}

pub(super) fn regular_file(path: &Path) -> Res<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failure(e)),
    };
    let meta = file.metadata().map_err(failure)?;
    // SAFETY: дескриптор остаётся открытым на всё время чтения структуры.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    if ok == 0
        || info.nNumberOfLinks != 1
        || is_link(&meta)
        || !meta.is_file()
        || fs::canonicalize(path).map_err(failure)? != path
    {
        return Err("Работа со ссылками или подменёнными файлами запрещена.".into());
    }
    Ok(Some(file))
}

pub(super) fn read_locked(path: &Path) -> Res<Option<String>> {
    let Some(file) = regular_file(path)? else {
        return Ok(None);
    };
    if file.metadata().map_err(failure)?.len() > MAX_FILE {
        return Err("Файл больше 1 МиБ.".into());
    }
    let mut text = String::new();
    file.take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidData {
                "Файл не является текстом в UTF-8.".to_owned()
            } else {
                failure(e)
            }
        })?;
    validate(&text)?;
    Ok(Some(text))
}

fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

pub(super) fn read(root: &Path, rel: &str) -> Res<Option<String>> {
    let rel = clean(rel)?;
    let (parent, name) = split(&rel);
    let Some(dir) = directory(root, parent, false)? else {
        return Ok(None);
    };
    read_locked(&dir.path.join(name))
}

pub(super) fn replace(
    root: &Path,
    rel: &str,
    expected: Option<&str>,
    next: Option<&str>,
) -> Res<()> {
    let rel = clean(rel)?;
    let (parent, name) = split(&rel);
    if let Some(text) = next {
        validate(text)?
    }
    let dir = directory(root, parent, expected.is_none() && next.is_some())?
        .ok_or("Папка уже не существует.")?;
    let path = dir.path.join(name);
    let verify = || -> Res<()> {
        if read_locked(&path)?.as_deref() != expected {
            return Err("Файл изменился с момента просмотра. Откройте сравнение заново.".into());
        }
        Ok(())
    };
    verify()?;
    let Some(content) = next else {
        return fs::remove_file(path).map_err(failure);
    };
    let tmp = dir
        .path
        .join(format!(".blackcore-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(failure)?;
    let result = (|| {
        file.write_all(content.as_bytes()).map_err(failure)?;
        file.sync_all().map_err(failure)?;
        drop(file);
        verify()?;
        if expected.is_some() {
            fs::rename(&tmp, &path).map_err(failure)
        } else {
            // Существующий файл не заменится даже при параллельном создании.
            fs::hard_link(&tmp, &path).map_err(failure)
        }
    })();
    if result.is_err() || expected.is_none() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) type FileEntry = (String, bool, u64);

fn list(root: &Path, rel: &str) -> Res<(Vec<FileEntry>, bool)> {
    let mut remaining = usize::MAX;
    list_limited(root, rel, &mut remaining)
}

// Automatic context also bounds the raw directory scan, including filtered entries.
pub(super) fn list_limited(
    root: &Path,
    rel: &str,
    remaining: &mut usize,
) -> Res<(Vec<FileEntry>, bool)> {
    let (entries, cut) = scan(root, rel, remaining, false)?;
    Ok((
        entries.into_iter().map(|(p, d, n, _)| (p, d, n)).collect(),
        cut,
    ))
}

pub(super) type Scanned = (String, bool, u64, u64);

pub(super) fn scan(
    root: &Path,
    rel: &str,
    remaining: &mut usize,
    strict: bool,
) -> Res<(Vec<Scanned>, bool)> {
    let dir = directory(root, rel, false)?.ok_or("Папка не существует.")?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for item in fs::read_dir(&dir.path).map_err(failure)? {
        if *remaining == 0 {
            truncated = true;
            break;
        }
        *remaining -= 1;
        let item = item.map_err(failure)?;
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !visible(&name) {
            continue;
        }
        let meta = match item.metadata() {
            Ok(m) => m,
            Err(e) if strict => return Err(failure(e)),
            Err(_) => continue,
        };
        if is_link(&meta) || !(meta.is_dir() || meta.is_file()) {
            if strict {
                return Err(format!(
                    "В проекте обнаружена ссылка или неподдерживаемый объект — {name}."
                ));
            }
            continue;
        }
        if entries.len() == MAX_ROWS {
            truncated = true;
            break;
        }
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        entries.push((path, meta.is_dir(), meta.len(), meta.last_write_time()));
    }
    entries.sort_by_cached_key(|(name, dir, _, _)| (!dir, name.to_lowercase()));
    Ok((entries, truncated))
}

pub(super) fn tree(root: &Path, rel: &str) -> Res<Value> {
    let (items, truncated) = list(root, rel)?;
    let rows = items
        .into_iter()
        .map(|(path, dir, size)| json!({"path":path, "dir":dir, "size":size}))
        .collect::<Vec<_>>();
    Ok(json!({"items":rows, "truncated":truncated}))
}

pub(super) fn search(root: &Path, query: &str) -> Res<Value> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || needle.len() > 256 {
        return Err("Введите до 256 байт для поиска.".into());
    }
    let mut dirs = vec![String::new()];
    let mut hits = vec![];
    let mut truncated = false;
    let mut scanned = 0;
    let mut budget = 32 * 1024 * 1024u64;
    'outer: while let Some(dir) = dirs.pop() {
        let (items, cut) = list(root, &dir)?;
        truncated |= cut;
        for (path, is_dir, size) in items {
            scanned += 1;
            if scanned > MAX_SCAN || hits.len() == MAX_SEARCH {
                truncated = true;
                break 'outer;
            }
            if is_dir {
                dirs.push(path);
                continue;
            }
            if path.to_lowercase().contains(&needle) {
                hits.push(json!({"path":path, "dir":false, "size":size}));
                continue;
            }
            if size > MAX_FILE {
                continue;
            }
            if size > budget {
                truncated = true;
                continue;
            }
            budget -= size;
            if let Ok(Some(text)) = read(root, &path) {
                if let Some((line, snippet)) = text
                    .lines()
                    .enumerate()
                    .find(|(_, s)| s.to_lowercase().contains(&needle))
                {
                    hits.push(json!({"path":path,"dir":false,"size":size,"line":line+1,"snippet":snippet.trim().chars().take(120).collect::<String>()}));
                }
            }
        }
    }
    Ok(json!({"items":hits, "truncated":truncated}))
}
