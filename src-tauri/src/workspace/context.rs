//! Ephemeral context for a local model. Queries only rank names discovered by a
//! bounded walk. They are never used as filesystem paths or commands.
use super::{field, files, Res};
use serde_json::{json, Value};
use std::{
    cmp::Reverse,
    collections::{HashSet, VecDeque},
    path::Path,
};

const MAX_PATHS: usize = 160;
const MAX_FILES: usize = 6;
const MAX_READS: usize = 96;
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
        )
}

// Omit the whole document for likely credentials, including multiline key
// blocks. This is a conservative filter, not a general secret detector.
fn sensitive(text: &str) -> bool {
    if [
        "private key-----",
        "bearer ",
        "github_pat_",
        "ghp_",
        "nvapi-",
        "sk-proj-",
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

struct Source {
    path: String,
    text: String,
    score: i32,
    hit: usize,
}

// Limit by encoded JSON size, including quote escaping and metadata. A hit
// near the end of a long file should still be inside the returned fragment.
fn excerpt(file: &Source, limit: usize) -> Option<(Value, usize)> {
    let mut width = file.text.len().min(limit);
    loop {
        let start = file.text.floor_char_boundary(
            file.hit
                .saturating_sub(width / 3)
                .min(file.text.len() - width),
        );
        let end = file.text.floor_char_boundary(start + width);
        let value = json!({"path":file.path,"text":&file.text[start..end],
            "partial":start != 0 || end != file.text.len()});
        let bytes = value.to_string().len();
        if bytes <= limit && end > start {
            return Some((value, bytes));
        }
        width = width.saturating_sub(bytes.saturating_sub(limit).max(1));
        if width < 24 {
            return None;
        }
    }
}

pub(super) fn select(root: &Path, data: &Value) -> Res<Value> {
    let budget = data["budget"].as_u64().unwrap_or(0).min(MAX_BUDGET) as usize;
    if budget < 256 {
        return Ok(json!({"paths":[], "files":[], "truncated":true}));
    }
    let query = field(data, "query")?
        .chars()
        .take(4096)
        .collect::<String>()
        .to_lowercase()
        .replace('\\', "/");
    let terms = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| (3..=72).contains(&s.chars().count()))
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
    let mut dirs = VecDeque::from([String::new()]);
    let mut entries = Vec::new();
    let mut remaining = 3000;
    let mut truncated = false;
    for _ in 0..72 {
        let Some(dir) = dirs.pop_front() else {
            break;
        };
        let (items, cut) = match files::list_limited(root, &dir, &mut remaining) {
            Ok(items) => items,
            Err(e) if dir.is_empty() => return Err(e),
            Err(_) => {
                truncated = true;
                continue;
            }
        };
        truncated |= cut;
        for (path, folder, size) in items {
            let lower = path.to_lowercase();
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            if !eligible(name, folder) {
                continue;
            }
            if folder {
                if path.matches('/').count() < 7 {
                    dirs.push_back(path.clone());
                } else {
                    truncated = true;
                }
                entries.push((Reverse(25), format!("{path}/"), None));
            } else {
                let score = relevance(&lower, name, &query, &terms);
                let read = size > 0 && !excluded.contains(&lower) && !excluded.contains(name);
                entries.push((Reverse(score), path, read.then_some(size)));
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
    let mut read_bytes = 2 * 1024 * 1024;
    let mut reads = 0;
    for (Reverse(mut score), path, size) in entries {
        if let Some(size) = size {
            if reads >= MAX_READS || size > 256 * 1024 || size > read_bytes {
                truncated = true;
            } else {
                reads += 1;
                read_bytes -= size;
                let Ok(Some(text)) = files::read(root, &path) else {
                    truncated = true;
                    continue;
                };
                let lower = text.to_lowercase();
                if sensitive(&lower) {
                    truncated = true;
                    continue;
                }
                let mut hit = None;
                for term in &terms {
                    if let Some(at) = lower.find(term) {
                        score += 60;
                        hit.get_or_insert(at);
                    }
                }
                candidates.push(Source {
                    path: path.clone(),
                    text,
                    score,
                    hit: hit.unwrap_or(0),
                });
            }
        }
        let cost = json!(path).to_string().len() + usize::from(!paths.is_empty());
        if paths.len() < MAX_PATHS && path_bytes + cost <= budget / 4 {
            paths.push(path);
            path_bytes += cost;
        } else {
            truncated = true;
        }
    }
    candidates.sort_by_key(|s| Reverse(s.score));
    let overhead = json!({"paths":[], "files":[], "truncated":false})
        .to_string()
        .len();
    let mut left = budget - path_bytes - overhead;
    let mut selected = Vec::new();
    let count = candidates.len();
    for file in &candidates {
        if selected.len() == MAX_FILES || left < 64 {
            break;
        }
        let comma = usize::from(!selected.is_empty());
        let available = left - comma;
        let limit = if count > selected.len() + 1 && file.score < 500 && available > 480 {
            available / 2
        } else {
            available
        };
        if let Some((entry, cost)) = excerpt(file, limit) {
            left -= cost + comma;
            truncated |= entry["partial"] == true;
            selected.push(entry);
        }
    }
    truncated |= selected.len() < count;
    Ok(json!({"paths": paths,"files": selected,"truncated":truncated}))
}
