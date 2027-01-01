//! Ephemeral context for a local model. Queries only rank names discovered by a
//! bounded walk. They are never used as filesystem paths or commands.
use super::{field, files, Res};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

const MAX_PATHS: usize = 160;
const MAX_FILES: usize = 6;
const MAX_BUDGET: u64 = 48_000;

// This policy is stricter than manual attachments. Skip unknown formats,
// configuration dumps and generated directories before opening any files.
fn eligible(name: &str, directory: bool) -> bool {
    if name.starts_with('.')
        || [
            "secret",
            "credential",
            "passwd",
            "password",
            "token",
            "cookie",
            "private_key",
            "apikey",
            "api_key",
        ]
        .iter()
        .any(|key| name.contains(key))
    {
        return false;
    }
    if directory {
        return !matches!(
            name,
            "build"
                | "dist"
                | "vendor"
                | "venv"
                | "env"
                | "__pycache__"
                | "out"
                | "coverage"
                | "bin"
                | "obj"
                | "generated"
                | "packages-cache"
                | "runtime"
                | "keys"
                | "certs"
                | "logs"
                | "cache"
                | "backups"
        );
    }
    if matches!(
        name,
        "readme"
            | "makefile"
            | "dockerfile"
            | "cargo.toml"
            | "cargo.lock"
            | "package-lock.json"
            | "tsconfig.json"
            | "jsconfig.json"
            | "pyproject.toml"
            | "package.json"
            | "go.mod"
            | "requirements.txt"
            | "cmakelists.txt"
    ) {
        return true;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !matches!(stem, "config" | "settings" | "keys" | "key" | "authdata")
        && !stem.ends_with(".min")
        && matches!(
            ext,
            "py" | "pyi"
                | "rs"
                | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "vue"
                | "svelte"
                | "css"
                | "scss"
                | "html"
                | "go"
                | "rb"
                | "php"
                | "java"
                | "kt"
                | "cs"
                | "c"
                | "cpp"
                | "cc"
                | "h"
                | "hpp"
                | "swift"
                | "dart"
                | "lua"
                | "sql"
                | "sh"
                | "ps1"
                | "md"
                | "mdx"
                | "rst"
                | "txt"
                | "json"
                | "yaml"
                | "yml"
                | "toml"
                | "xml"
                | "bat"
                | "cmd"
        )
}

// Omit the whole document for likely credentials, including multiline key
// blocks. This is a conservative filter, not a general secret detector.
static CREDENTIAL: LazyLock<regex::Regex> = LazyLock::new(|| {
    // Match secondary fields in minified JSON and inline assignments, too.
    regex::Regex::new(concat!(
        r#"(?:token|password|passwd|passphrase|secret|api[-_]?key|access[-_]?key|private[-_]?key|database_url|authorization|cookie|пароль)["']?\s*[:=]"#,
        r"|(?:sk-|hf_|aiza|xai-|glpat-|rk_live_|sk_live_)[a-z0-9._-]{16,}",
        r"|eyj[a-z0-9_-]{9,}\.[a-z0-9_-]{6,}\.[a-z0-9_-]{6,}",
        r#"|[a-z][a-z+.-]*://[^\s/:@]{1,128}:[^\s/@]{1,256}@"#
    )).unwrap()
});

fn sensitive(text: &str) -> bool {
    if CREDENTIAL.is_match(text)
        || [
            "private key-----",
            "bearer ",
            "github_pat_",
            "ghp_",
            "nvapi-",
            "sk-proj-",
            "sk-ant-",
            "gho_",
            "ghs_",
            "xoxp-",
            "sk-or-",
            "gsk_",
            "akia",
            "xoxb-",
        ]
        .iter()
        .any(|s| text.contains(s))
    {
        return true;
    }
    text.lines().any(|line| {
        let Some((name, _)) = line.split_once(['=', ':']) else {
            return false;
        };
        [
            "token",
            "password",
            "passwd",
            "secret",
            "api_key",
            "apikey",
            "api-key",
            "access_key",
            "private_key",
            "database_url",
            "authorization",
            "cookie",
            "пароль",
        ]
        .iter()
        .any(|key| name.contains(key))
    })
}

pub(super) fn is_sensitive(text: &str) -> bool {
    sensitive(&text.to_lowercase())
}

fn rules<'a>(lines: impl Iterator<Item = &'a str>) -> Res<Gitignore> {
    let mut builder = GitignoreBuilder::new(".");
    let invalid = |_| "Некорректное правило исключений в проекте.".to_string();
    builder.case_insensitive(true).map_err(&invalid)?;
    let mut length = 0;
    for (i, line) in lines.enumerate() {
        length += line.len();
        if i >= 4096 || length > 128 * 1024 || line.len() > 4096 {
            return Err("Слишком много правил исключений. Автоподбор остановлен.".into());
        }
        builder
            .add_line(None, line.trim_start_matches('\u{feff}'))
            .map_err(&invalid)?;
    }
    builder.build().map_err(invalid)
}

// Read .gitignore through the same locked file handles as source. Never let a
// repository rule re-enable a path explicitly excluded by the user.
pub(super) struct Policy {
    user: Gitignore,
    dirs: HashMap<String, Gitignore>,
}

impl Policy {
    pub(super) fn new(data: &Value) -> Res<Self> {
        let list = match &data["ignore"] {
            Value::Null => &[][..],
            Value::Array(values) => values.as_slice(),
            _ => return Err("Исключения проекта должны быть списком.".into()),
        };
        let patterns = list
            .iter()
            .map(|v| v.as_str().ok_or("Недопустимый шаблон исключений."))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            user: rules(patterns.into_iter())?,
            dirs: HashMap::new(),
        })
    }

    pub(super) fn allows(&mut self, root: &Path, path: &str, directory: bool) -> Res<bool> {
        let path = files::clean(path)?;
        let mut start = 0;
        let mut parents = Vec::new();
        for part in path.split('/') {
            let end = start + part.len();
            let folder = end < path.len() || directory;
            let current = &path[..end];
            if !eligible(&part.to_lowercase(), folder)
                || self.user.matched(current, folder).is_ignore()
            {
                return Ok(false);
            }
            let prefix = &path[..start];
            if !self.dirs.contains_key(prefix) {
                let name = format!("{prefix}.gitignore");
                let text = files::read(root, &name)?;
                let set = match text {
                    Some(text) => rules(text.lines())?,
                    None => Gitignore::empty(),
                };
                self.dirs.insert(prefix.to_owned(), set);
            }
            parents.push(prefix);
            for &parent in parents.iter().rev() {
                let matched = self.dirs[parent].matched(&path[parent.len()..end], folder);
                if matched.is_ignore() {
                    return Ok(false);
                }
                if matched.is_whitelist() {
                    break;
                }
            }
            start = end + 1;
        }
        Ok(true)
    }
}

fn relevance(path: &str, name: &str, query: &str, terms: &[&str]) -> i32 {
    let stem = name.split('.').next().unwrap_or(name);
    let mut score = match stem {
        "main" | "__main__" | "app" | "index" | "server" | "bot" | "lib" | "program" => 40,
        "readme" => 35,
        "package" | "cargo" | "pyproject" | "requirements" => 18,
        _ => 0,
    };
    score -= path.matches('/').count() as i32;
    if query.contains(path) {
        score += 1_000;
    } else if query.contains(name) || terms.contains(&stem) {
        score += 500;
    } else if terms.iter().any(|term| name.contains(term)) {
        score += 100;
    }
    score
}

struct Entry {
    modified: u64,
    size: u64,
    lower: String,
    symbols: Vec<(String, usize)>,
}

struct Index {
    root: PathBuf,
    entries: HashMap<String, Entry>,
}
static INDEX: Mutex<Option<Index>> = Mutex::new(None);
pub(super) fn clear(root: &Path) {
    let mut index = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    if index.as_ref().is_some_and(|v| v.root == root) {
        *index = None;
    }
}

static DEFINITION: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
    r"(?m)^\s*(?:(?:pub(?:\(crate\))?|export|public|private|internal|protected|static|abstract|async|default|final|sealed|unsafe)\s+)*(?:class|interface|enum|trait|def|fn|func|function|record|struct|type|const|let|var|module)\s+([\w$]+)"
).unwrap()
});

impl Entry {
    fn new(modified: u64, text: &str) -> Option<Self> {
        let lower = text.to_lowercase();
        if sensitive(&lower) {
            return None;
        }
        let symbols = DEFINITION
            .captures_iter(text)
            .take(512)
            .filter_map(|m| {
                let name = m.get(1)?;
                (name.len() <= 128).then(|| (name.as_str().to_lowercase(), name.start()))
            })
            .collect();
        Some(Self {
            size: text.len() as u64,
            modified,
            lower,
            symbols,
        })
    }

    // Prefer the definition to a use, comment or import. The hit in a symbol
    // declaration is a byte offset into the original UTF-8 string.
    fn rank(&self, terms: &[&str]) -> (i32, usize) {
        let mut score = 0;
        let mut first = None;
        for term in terms {
            if let Some(at) = self.lower.find(term) {
                score += 60;
                first.get_or_insert(at);
            }
        }
        let mut best = 0;
        for (symbol, at) in &self.symbols {
            let weight = if terms.contains(&symbol.as_str()) {
                350
            } else if terms.iter().any(|s| symbol.contains(s)) {
                100
            } else {
                0
            };
            if weight > best {
                first = Some(*at);
                best = weight;
            }
        }
        (score + best, first.unwrap_or(0))
    }
}

fn fragment(path: &str, text: &str, start: usize, end: usize) -> Value {
    let start_line = 1 + text[..start].bytes().filter(|&b| b == b'\n').count();
    let snippet = &text[start..end];
    let end_line = start_line + snippet.lines().count().saturating_sub(1);
    json!({"path":path,"text":snippet,"partial":start>0 || end<text.len(),
        "startLine":start_line,"endLine":end_line})
}

// Limit by encoded JSON size, including quote escaping and metadata.
fn excerpt(path: &str, text: &str, hit: usize, limit: usize) -> Option<(Value, usize)> {
    let mut width = text.len().min(limit);
    while width > 0 {
        let start = text.floor_char_boundary(hit.saturating_sub(width / 3).min(text.len() - width));
        let end = text.floor_char_boundary(start + width);
        let value = fragment(path, text, start, end);
        let bytes = value.to_string().len();
        if bytes <= limit && end > start {
            return Some((value, bytes));
        }
        let diff = bytes.saturating_sub(limit).max(1);
        width = width.saturating_sub(diff.min((width / 2).max(1)));
    }
    None
}

pub(super) fn read(root: &Path, data: &Value) -> Res<Value> {
    let path = files::clean(field(data, "path")?)?;
    if !Policy::new(data)?.allows(root, &path, false)? {
        return Err("Путь исключён из чтения агентом.".into());
    }
    let Some(text) = files::read(root, &path)? else {
        return if data["allowMissing"] == true {
            Ok(json!({"missing":true}))
        } else {
            Err("Файл отсутствует.".into())
        };
    };
    if is_sensitive(&text) {
        return Err("Файл исключён из-за возможных секретов.".into());
    }
    // The local review pane needs the exact version, including prompt-sized
    // files that would only fit as an excerpt in the agent conversation.
    if data["allowMissing"] == true
        && data["budget"].as_u64() == Some(1_048_576)
        && data["startLine"].is_null()
        && data["endLine"].is_null()
    {
        return Ok(fragment(&path, &text, 0, text.len()));
    }
    let first = data["startLine"].as_u64().unwrap_or(1) as usize;
    let last = data["endLine"].as_u64().unwrap_or(1_048_577).min(1_048_577) as usize;
    let limit = data["budget"]
        .as_u64()
        .unwrap_or(MAX_BUDGET)
        .clamp(256, MAX_BUDGET) as usize;
    if first == 0 || last < first || first > text.lines().count().max(1) {
        return Err("Проверьте диапазон строк.".into());
    }
    let mut offsets = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1));
    let start = offsets.nth(first - 1).unwrap_or(text.len());
    let mut end = offsets
        .nth(last - first)
        .unwrap_or(text.len())
        .min(start + limit);
    end = text.floor_char_boundary(end);
    loop {
        let value = fragment(&path, &text, start, end);
        let len = value.to_string().len();
        if len <= limit {
            return Ok(value);
        }
        if end <= start {
            return Err("Увеличьте лимит чтения файла.".into());
        }
        end = text.floor_char_boundary(end - (len - limit).min((end - start).div_ceil(2)));
    }
}
pub(super) fn select(root: &Path, data: &Value, op: &str) -> Res<Value> {
    let budget = data["budget"]
        .as_u64()
        .unwrap_or(MAX_BUDGET)
        .min(MAX_BUDGET) as usize;
    if budget < 256 {
        return Ok(json!({"paths":[], "files":[], "truncated":true}));
    }
    let tree = op == "ws.agentTree";
    let query = if tree { "" } else { field(data, "query")? }
        .chars()
        .take(4096)
        .collect::<String>()
        .to_lowercase()
        .replace('\\', "/");
    let terms = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| (2..=72).contains(&s.chars().count()))
        .filter(|s| {
            !matches!(
                *s,
                "the"
                    | "and"
                    | "please"
                    | "код"
                    | "проект"
                    | "проекта"
                    | "файл"
                    | "файле"
                    | "проверь"
                    | "ошибки"
                    | "что"
                    | "как"
                    | "это"
                    | "этом"
                    | "для"
            )
        })
        .take(12)
        .collect::<Vec<_>>();
    let excluded: HashSet<_> = data["exclude"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|name| name.replace('\\', "/").to_lowercase())
        .collect();
    let mut policy = Policy::new(data)?;
    let mut dirs = VecDeque::from([String::new()]);
    let mut entries = Vec::new();
    let mut remaining = 12000;
    let mut truncated = false;
    for _ in 0..400 {
        let Some(dir) = dirs.pop_front() else {
            break;
        };
        let (items, cut) = match files::scan(root, &dir, &mut remaining, false) {
            Ok(items) => items,
            Err(e) if dir.is_empty() => return Err(e),
            Err(_) => {
                truncated = true;
                continue;
            }
        };
        truncated |= cut;
        for (path, folder, size, modified) in items {
            if !policy.allows(root, &path, folder)? {
                continue;
            }
            if folder {
                if path.matches('/').count() < 16 {
                    dirs.push_back(path.clone());
                } else {
                    truncated = true;
                }
                entries.push((Reverse(25), format!("{path}/"), None));
            } else {
                let lower = path.to_lowercase();
                let name = lower.rsplit('/').next().unwrap_or(&lower);
                let score = relevance(&lower, name, &query, &terms);
                let include = !excluded.contains(&lower) && !excluded.contains(name);
                entries.push((Reverse(score), path, Some((size, modified, include))));
            }
        }
        if remaining == 0 {
            break;
        }
    }
    truncated |= !dirs.is_empty();
    entries.sort_unstable();
    let mut paths = Vec::new();
    let mut candidates = Vec::new();
    let mut path_bytes = 0;
    let mut read_bytes = 16 * 1024 * 1024u64;
    let mut index_guard = INDEX.lock().map_err(|_| super::BUSY)?;
    let mut previous = index_guard
        .take()
        .filter(|x| x.root == root)
        .map(|x| x.entries)
        .unwrap_or_default();
    let mut entries_by_path = HashMap::new();
    for (Reverse(mut score), path, meta) in entries {
        if let Some((size, modified, include)) = meta {
            if entries_by_path.len() >= 1024 || size > 256 * 1024 || size > read_bytes {
                truncated = true;
                continue;
            }
            read_bytes -= size;
            let item = previous
                .remove(&path)
                .filter(|old| modified != 0 && old.modified == modified && old.size == size)
                .or_else(|| {
                    let text = files::read(root, &path).ok()??;
                    if text.len() as u64 != size {
                        return None;
                    }
                    Entry::new(modified, &text)
                });
            let Some(item) = item else {
                truncated = true;
                continue;
            };
            if !tree && include && size > 0 {
                let (bonus, hit) = item.rank(&terms);
                score += bonus;
                let direct = !query.is_empty() && path.to_lowercase().contains(&query);
                if op != "ws.agentSearch" || bonus > 0 || score >= 75 || direct {
                    candidates.push((Reverse(score), path.clone(), hit));
                }
            }
            entries_by_path.insert(path.clone(), item);
        }
        let cost = json!(path).to_string().len() + usize::from(!paths.is_empty());
        let max_paths = if tree {
            budget.saturating_sub(64)
        } else {
            budget / 4
        };
        if paths.len() < if tree { 1024 } else { MAX_PATHS } && path_bytes + cost <= max_paths {
            paths.push(path);
            path_bytes += cost;
        } else {
            truncated = true;
        }
    }
    *index_guard = Some(Index {
        root: root.to_owned(),
        entries: entries_by_path,
    });
    drop(index_guard);
    candidates.sort_by_key(|item| item.0);
    let overhead = json!({"paths":[], "files":[], "truncated":false})
        .to_string()
        .len();
    let mut left = budget.saturating_sub(path_bytes + overhead);
    let mut selected = Vec::new();
    let count = candidates.len();
    for (Reverse(score), path, hit) in &candidates {
        if selected.len() == MAX_FILES || left < 64 {
            break;
        }
        // Never send cached source. Reopen under the project guard and rescan
        // for credentials, including when a timestamp was preserved externally.
        let Ok(Some(text)) = files::read(root, path) else {
            truncated = true;
            continue;
        };
        if text.len() > 256 * 1024 || is_sensitive(&text) {
            paths.retain(|p| p != path);
            truncated = true;
            continue;
        }
        let comma = usize::from(!selected.is_empty());
        let available = left - comma;
        let limit = if count > selected.len() + 1 && *score < 500 && available > 480 {
            available / 2
        } else {
            available
        };
        if let Some((entry, cost)) = excerpt(path, &text, *hit, limit) {
            left -= cost + comma;
            truncated |= entry["partial"] == true;
            selected.push(entry);
        }
    }
    truncated |= selected.len() < count;
    Ok(json!({"paths":paths,"files":selected,"truncated":truncated}))
}
