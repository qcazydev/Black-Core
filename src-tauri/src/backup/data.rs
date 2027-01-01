//! Only portable settings and data are exported. Credentials, project grants, recent
//! folders, automatic model launches and network consent stay on the original machine.
use super::{
    archive::{self, Manifest, Output},
    *,
};
use regex::Regex;
use rusqlite::{params, Connection};
use std::sync::LazyLock;

pub(super) struct Snapshot {
    pub docs: Value,
    pub roots: BTreeSet<String>,
    pub digest: [u8; 32],
}
const APP: &[&str] = &[
    "provider",
    "configs",
    "panel",
    "size",
    "themeCompact",
    "idleMinutes",
    "notifications",
    "agentLimits",
];
const PROFILES: &[&str] = &["profiles", "generations", "presets"];
const CONFIG: &[&str] = &[
    "provider",
    "model",
    "baseUrl",
    "temperature",
    "topP",
    "context",
    "maxTokens",
    "reasoning",
    "limitReasoning",
    "inputPrice",
    "outputPrice",
    "supportsTools",
];
const PROJECT: &[&str] = &[
    "id",
    "name",
    "instructions",
    "autoContext",
    "memory",
    "skills",
    "excludes",
];

pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && !matches!(s, "__proto__" | "prototype" | "constructor")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn snapshot_in(db: &Connection) -> Res<Snapshot> {
    let mut docs = json!({"chat":{},"project":{},"settings":{}});
    let mut sha = Sha256::new();
    let mut stmt = db
        .prepare(
            "SELECT kind, id, value FROM docs WHERE kind IN ('project','chat')
         OR (kind='settings' AND id IN ('main','skills')) ORDER BY kind,id",
        )
        .map_err(err)?;
    let mut rows = stmt.query([]).map_err(err)?;
    while let Some(row) = rows.next().map_err(err)? {
        let kind: String = row.get(0).map_err(err)?;
        let id: String = row.get(1).map_err(err)?;
        let value: String = row.get(2).map_err(err)?;
        for v in [&kind, &id, &value] {
            sha.update(v.as_bytes());
            sha.update([0]);
        }
        docs[&kind][&id] = serde_json::from_str(&value).map_err(err)?;
    }
    let mut stmt = db
        .prepare("SELECT path FROM roots ORDER BY path")
        .map_err(err)?;
    let roots: BTreeSet<String> = stmt
        .query_map([], |r| r.get(0))
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    for v in &roots {
        sha.update(v.as_bytes());
        sha.update([0]);
    }
    Ok(Snapshot {
        docs,
        roots,
        digest: sha.finalize().into(),
    })
}
pub(super) fn snapshot(store: &Store) -> Res<Snapshot> {
    let mut db = store.db()?;
    let tx = db.transaction().map_err(err)?;
    let result = snapshot_in(&tx)?;
    tx.commit().map_err(err)?;
    Ok(result)
}

pub(super) fn secret(text: &str) -> bool {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
      r#"(?i)(?:-----BEGIN [\w ]*PRIVATE KEY-----|\b(?:sk-|nvapi-|ghp_|github_pat_|gsk_|xox[baprs]-|hf_|AKIA)[a-z0-9._-]{8,}|\b(?:bearer|basic)\s+[a-z0-9._/+~-]{8,}|\b(?:api[_-]?key|access[_-]?key|private[_-]?key|password|passwd|secret|(?:access[_-]?|refresh[_-]?)?token|authorization|пароль)["'\s]*[:=]\s*["']?[^\s'"{}]{4,}|://\S+:\S+@)"#
    ).unwrap()
    });
    TOKEN.is_match(text)
}
fn reserved(name: &str) -> bool {
    matches!(name, "__proto__" | "constructor" | "prototype")
        || matches!(
            name.to_lowercase().replace(['-', '_'], "").as_str(),
            "key"
                | "apikey"
                | "password"
                | "privatekey"
                | "accesskey"
                | "secret"
                | "token"
                | "authorization"
                | "credentials"
                | "accesstoken"
                | "refreshtoken"
                | "cookie"
                | "secretkey"
                | "confirmedcontext"
                | "cloudconfirmed"
                | "groqfreeconfirmed"
        )
}
fn unsafe_endpoint(endpoint: &str) -> bool {
    !endpoint.is_empty()
        && reqwest::Url::parse(endpoint).map_or(true, |url| {
            !matches!(url.scheme(), "http" | "https")
                || url.password().is_some()
                || !url.username().is_empty()
                || url.query().is_some()
                || url.fragment().is_some()
                || secret(url.as_str())
        })
}
fn scrub(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(scrub),
        Value::Object(map) => {
            map.retain(|name, _| !reserved(name) && !secret(name));
            for (key, value) in map {
                if key == "baseUrl" && value.as_str().is_some_and(unsafe_endpoint) {
                    *value = json!("");
                }
                if key != "image" || !image_data(value) {
                    scrub(value)
                }
            }
        }
        Value::String(s) if secret(s) => *s = "[Скрыто при резервном копировании]".to_string(),
        _ => (),
    }
}
fn subset(source: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &k in keys {
        if let Some(value) = source.get(k) {
            out[k] = value.clone()
        }
    }
    out
}
pub(super) fn select(s: &Snapshot, options: &Selection) -> Res<Value> {
    let mut out = json!({});
    let settings = &s.docs["settings"];
    if options.includes("chats") {
        out["chats"] = s.docs["chat"].clone()
    }
    if options.includes("projects") {
        let mut projects = json!({});
        for (id, p) in s.docs["project"].as_object().ok_or(INVALID)? {
            projects[id] = subset(p, PROJECT);
        }
        out["projects"] = projects;
    }
    if options.includes("skills") {
        out["skills"] = settings["skills"]["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into()
    }
    if options.includes("profiles") {
        out["profiles"] = subset(&settings["main"], PROFILES);
        // Remote provider profile IDs also encode the endpoint as a JSON tuple.
        // Omitting credentials from the config alone would still leak them in the key.
        for key in ["generations", "presets"] {
            if let Some(entries) = out["profiles"].get_mut(key).and_then(Value::as_object_mut) {
                entries.retain(|id, item| {
                    if id.starts_with('[')
                        && serde_json::from_str::<[String; 3]>(id)
                            .map_or(true, |parts| unsafe_endpoint(&parts[1]))
                    {
                        return false;
                    }
                    if key == "generations" {
                        *item = subset(item, CONFIG);
                    }
                    true
                });
            }
        }
    }
    if options.includes("settings") {
        out["settings"] = subset(&settings["main"], APP);
        if let Some(configs) = out["settings"]
            .get_mut("configs")
            .and_then(Value::as_object_mut)
        {
            for value in configs.values_mut() {
                *value = subset(value, CONFIG);
            }
        }
    }
    scrub(&mut out);
    Ok(out)
}

fn strings(v: &Value) -> bool {
    v.is_array() && v.as_array().unwrap().iter().all(Value::is_string)
}
fn valid_config(v: &Value) -> bool {
    v["model"].is_string()
        && v["baseUrl"].as_str().is_some_and(|s| !unsafe_endpoint(s))
        && subset(v, CONFIG) == *v
        && v["provider"].as_str().is_some_and(provider)
        && ["context", "maxTokens"].iter().all(|k| {
            v[*k]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= i32::MAX as u64)
        })
}
fn provider(p: &str) -> bool {
    matches!(
        p,
        "builtin"
            | "lmstudio"
            | "ollama"
            | "compatible"
            | "opencode"
            | "nvidia"
            | "openrouter"
            | "groq"
            | "openai"
            | "anthropic"
            | "gemini"
    )
}
fn image_data(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.split_once(',').is_some_and(|(header, payload)| {
            matches!(
                header,
                "data:image/png;base64"
                    | "data:image/jpeg;base64"
                    | "data:image/webp;base64"
                    | "data:image/gif;base64"
            ) && payload
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'='))
        })
    })
}
fn attachments(item: &Value) -> bool {
    item.get("files").is_none_or(|fs| {
        fs.as_array().is_some_and(|files| {
            files.iter().all(|file| {
                file["name"].is_string()
                    && file.get("content").is_none_or(Value::is_string)
                    && file.get("image").is_none_or(image_data)
            })
        })
    })
}
fn chat_valid(c: &Value) -> bool {
    c["title"].is_string()
        && c["at"].is_number()
        && c.get("draft").is_none_or(Value::is_string)
        && c.get("summary")
            .is_none_or(|v| v["through"].is_string() && v["text"].is_string())
        && attachments(c)
        && c["messages"].as_array().is_some_and(|items| {
            items.iter().all(|m| {
                matches!(m["role"].as_str(), Some("assistant" | "user"))
                    && m["content"].is_string()
                    && m["id"].is_string()
                    && m.get("reasoning").is_none_or(Value::is_string)
                    && attachments(m)
                    && m.get("edits").is_none_or(|v| {
                        v.as_array().is_some_and(|items| {
                            items
                                .iter()
                                .all(|e| e["path"].is_string() && e["content"].is_string())
                        })
                    })
                    && m.get("projectContext").is_none_or(|v| {
                        v["files"]
                            .as_array()
                            .is_some_and(|a| a.iter().all(|f| f["path"].is_string()))
                            && v.get("warning").is_none_or(Value::is_string)
                    })
                    && m.get("agent").is_none_or(|v| {
                        v["stage"].is_string()
                            && strings(&v["events"])
                            && strings(&v["files"])
                            && strings(&v["checks"])
                            && v.get("plan").is_none_or(Value::is_string)
                            && v["step"].is_number()
                            && v["tokens"].is_number()
                    })
            })
        })
}
pub(super) fn validate(v: &Value) -> Res<()> {
    if v.as_object()
        .is_none_or(|o| o.keys().any(|k| !SECTIONS.contains(&k.as_str())))
    {
        return Err(INVALID.into());
    }
    for section in ["chats", "projects"] {
        if let Some(entries) = v.get(section) {
            for (id, entry) in entries.as_object().ok_or(INVALID)? {
                if !valid_id(id) || entry["id"] != *id {
                    return Err(INVALID.into());
                }
                if section == "chats" {
                    if !chat_valid(entry) {
                        return Err(INVALID.into());
                    }
                } else if !entry["name"].is_string()
                    || !entry["instructions"].is_string()
                    || !entry.get("skills").is_none_or(strings)
                    || !entry.get("excludes").is_none_or(strings)
                    || !entry.get("memory").is_none_or(|m| {
                        m.as_object()
                            .is_some_and(|o| o.values().all(Value::is_string))
                    })
                    || subset(entry, PROJECT) != *entry
                {
                    return Err(INVALID.into());
                }
            }
        }
    }
    if let Some(items) = v.get("skills") {
        let mut ids = BTreeSet::new();
        for skill in items.as_array().ok_or(INVALID)? {
            let id = skill["id"].as_str().ok_or(INVALID)?;
            if !valid_id(id)
                || !ids.insert(id)
                || !skill["name"].is_string()
                || !skill["description"].is_string()
                || !skill["instructions"].is_string()
                || !skill["requiresTools"].is_boolean()
            {
                return Err(INVALID.into());
            }
        }
    }
    if let Some(prefs) = v.get("settings") {
        if subset(prefs, APP) != *prefs
            || prefs
                .get("provider")
                .is_some_and(|v| !v.as_str().is_some_and(provider))
            || prefs
                .get("size")
                .is_some_and(|v| !v.as_u64().is_some_and(|n| (6..=60).contains(&n)))
            || prefs.get("agentLimits").is_some_and(|v| {
                !v.is_object()
                    || ["steps", "minutes", "tokens"]
                        .iter()
                        .any(|k| !v[*k].is_number())
            })
        {
            return Err(INVALID.into());
        }
        if let Some(configs) = prefs.get("configs") {
            for (k, v) in configs.as_object().ok_or(INVALID)? {
                if v["provider"] != *k || !valid_config(v) {
                    return Err(INVALID.into());
                }
            }
        }
    }
    if let Some(profiles) = v.get("profiles") {
        if subset(profiles, PROFILES) != *profiles {
            return Err(INVALID.into());
        }
        for &key in PROFILES {
            let Some(entries) = profiles.get(key) else {
                continue;
            };
            for (id, item) in entries.as_object().ok_or(INVALID)? {
                if reserved(id)
                    || id.starts_with(['\\', '/'])
                    || !item.is_object()
                    || match key {
                        "profiles" => {
                            !matches!(
                                item["backend"].as_str(),
                                Some("cpu" | "mixed" | "gpu" | "auto" | "cuda")
                            ) || !item["context"].is_u64()
                        }
                        "generations" => !valid_config(item),
                        _ => !item["active"].is_string(),
                    }
                {
                    return Err(INVALID.into());
                }
            }
        }
    }
    Ok(())
}

pub(super) fn unbound(m: &Manifest, s: &Snapshot) -> BTreeSet<String> {
    m.data["projects"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys())
        .filter(|id| {
            !s.docs["project"][*id]["root"]
                .as_str()
                .is_some_and(|v| s.roots.contains(v))
        })
        .cloned()
        .collect()
}
pub(super) fn preview(p: &Preview, m: &Manifest, s: &Snapshot) -> Value {
    let mut sections = json!({});
    for key in SECTIONS {
        let Some(items) = m.data.get(key) else {
            continue;
        };
        let main = &s.docs["settings"]["main"];
        let (count, conflicts) = match key {
            "skills" => {
                let skills = items.as_array().unwrap();
                (
                    skills.len(),
                    skills
                        .iter()
                        .filter(|v| {
                            s.docs["settings"]["skills"]["items"]
                                .as_array()
                                .is_some_and(|old| old.iter().any(|i| i["id"] == v["id"]))
                        })
                        .count(),
                )
            }
            "profiles" => {
                let mut stats = (0, 0);
                for &k in PROFILES {
                    if let Some(entries) = items[k].as_object() {
                        stats.0 += entries.len();
                        stats.1 += entries
                            .keys()
                            .filter(|id| main[k].get(*id).is_some())
                            .count()
                    }
                }
                stats
            }
            _ => {
                let other = match key {
                    "projects" => &s.docs["project"],
                    "chats" => &s.docs["chat"],
                    _ => main,
                };
                let entries = items.as_object().unwrap();
                (
                    entries.len(),
                    entries.keys().filter(|id| other.get(*id).is_some()).count(),
                )
            }
        };
        sections[key] = json!({"count":count,"conflicts":conflicts});
    }
    json!({"file":p.path,"token":p.token,"created":m.created,"sections":sections,"omitted":m.omitted,
        "projects":p.bindable.iter().map(|id|json!({"id":id,"name":m.data["projects"][id]["name"]})).collect::<Vec<_>>(),
        "groups":m.groups.iter().map(|g|g.summary()).collect::<Vec<_>>()})
}

fn save(db: &Connection, kind: &str, id: &str, value: &Value) -> Res<()> {
    db.execute(
        "INSERT OR REPLACE INTO docs(kind,id,value) VALUES(?,?,?)",
        params![kind, id, value.to_string()],
    )
    .map_err(err)?;
    Ok(())
}
pub(super) fn apply(
    store: &Store,
    preview: &Preview,
    opts: &Selection,
    m: &Manifest,
    out: &Output,
) -> Res<Value> {
    let mut db = store.db()?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    let s = snapshot_in(&tx)?;
    if preview.current != s.digest {
        return Err(STALE.into());
    }
    let mut imported = 0;
    let mut skipped = 0;
    let mut new_roots = Vec::new();
    let mut known = s.docs["project"]
        .as_object()
        .ok_or(INVALID)?
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    if opts.includes("projects") {
        for (id, project) in m.data["projects"].as_object().ok_or(INVALID)? {
            if !opts.replace && known.contains(id) {
                skipped += 1;
                continue;
            }
            let mut project = project.clone();
            let current = s.docs["project"][id]["root"]
                .as_str()
                .filter(|v| s.roots.contains(*v));
            // An archived path can never authorize a folder. Only use an existing grant,
            // a new folder extracted by this operation, or an explicit native picker.
            let Some(root) = current
                .or_else(|| out.folders.get(&format!("p-{id}")).and_then(|p| p.to_str()))
                .or_else(|| preview.bindings.get(id).map(String::as_str))
            else {
                skipped += 1;
                continue;
            };
            if current.is_none() {
                local_only(Path::new(root))?;
                if !Path::new(root).is_dir() {
                    return Err("Папка проекта недоступна.".into());
                }
                if s.roots.contains(root) || new_roots.iter().any(|r| r == root) {
                    return Err("Эта папка уже привязана к проекту.".into());
                }
                tx.execute("INSERT INTO roots(path) VALUES(?)", [root])
                    .map_err(err)?;
                new_roots.push(root.to_string());
            }
            project["root"] = root.into();
            save(&tx, "project", id, &project)?;
            known.insert(id.clone());
            imported += 1;
        }
    }
    if opts.includes("chats") {
        for (id, c) in m.data["chats"].as_object().ok_or(INVALID)? {
            if !opts.replace && s.docs["chat"].get(id).is_some() {
                skipped += 1;
                continue;
            }
            let mut chat = c.clone();
            if !chat["project"]
                .as_str()
                .is_some_and(|id| known.contains(id))
            {
                chat.as_object_mut().unwrap().remove("project");
            }
            save(&tx, "chat", id, &chat)?;
            imported += 1;
        }
    }
    if opts.includes("skills") {
        let mut items = s.docs["settings"]["skills"]["items"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for skill in m.data["skills"].as_array().ok_or(INVALID)? {
            let copy = subset(
                skill,
                &["id", "name", "description", "instructions", "requiresTools"],
            );
            if let Some(old) = items.iter_mut().find(|i| i["id"] == skill["id"]) {
                if !opts.replace {
                    skipped += 1;
                    continue;
                }
                *old = copy;
            } else {
                items.push(copy)
            }
            imported += 1;
        }
        save(&tx, "settings", "skills", &json!({"items":items}))?;
    }
    let mut main = s.docs["settings"]["main"].clone();
    if !main.is_object() {
        main = json!({})
    }
    let mut changed = false;
    let mut paths = BTreeMap::new();
    for g in m.groups.iter().filter(|g| g.model()) {
        if let Some(folder) = out.folders.get(&g.id) {
            let path = folder.join(&g.files[0].path);
            paths.insert(&g.id, path.to_string_lossy().to_string());
            let model = crate::engine::backup_model(&path)?;
            if !main["local"].is_array() {
                main["local"] = json!([])
            }
            main["local"].as_array_mut().unwrap().push(model);
            changed = true;
        }
    }
    if opts.includes("profiles") {
        for &k in PROFILES {
            if let Some(entries) = m.data["profiles"][k].as_object() {
                for (id, item) in entries {
                    let key = paths.get(&archive::model_id(id)).unwrap_or(id);
                    if !opts.replace && main[k].get(key).is_some() {
                        skipped += 1;
                        continue;
                    }
                    main[k][key] = item.clone();
                    changed = true;
                    imported += 1;
                }
            }
        }
    }
    if opts.includes("settings") {
        for (k, item) in m.data["settings"].as_object().ok_or(INVALID)? {
            if !opts.replace && main.get(k).is_some() {
                skipped += 1;
                continue;
            }
            main[k] = item.clone();
            changed = true;
            imported += 1;
        }
    }
    if changed {
        // Imported models are never marked active. Preserve the existing choice
        // unless its active model would start with an unreviewed tuning profile.
        if main["active"]
            .as_str()
            .is_some_and(|id| main["profiles"][id] != s.docs["settings"]["main"]["profiles"][id])
        {
            main["autoLoad"] = false.into();
        }
        save(&tx, "settings", "main", &main)?;
    }
    check()?;
    let mut granted = Vec::new();
    let commit = (|| {
        for root in &new_roots {
            crate::workspace::authorize(root)?;
            granted.push(root);
        }
        tx.commit().map_err(err)
    })();
    if let Err(e) = commit {
        for root in granted {
            crate::workspace::revoke(root)
        }
        return Err(e);
    }
    Ok(json!({"imported":imported,"skipped":skipped,"folder":out.root}))
}
