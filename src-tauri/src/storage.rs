use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let version: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > 1 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS docs (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind,id));
            CREATE TABLE IF NOT EXISTS roots (path TEXT PRIMARY KEY NOT NULL);
            CREATE TABLE IF NOT EXISTS samples (at INTEGER PRIMARY KEY, value TEXT NOT NULL);
            PRAGMA user_version=1;
            COMMIT;")?;
        Ok(Self(Mutex::new(db)))
    }
    pub(crate) fn db(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.0
            .lock()
            .map_err(|_| "Хранилище занято после сбоя".into())
    }
    pub fn root(&self, path: &str) -> Result<(), String> {
        self.db()?
            .execute("INSERT OR IGNORE INTO roots VALUES(?)", [path])
            .map_err(err)?;
        Ok(())
    }
    pub fn roots(&self) -> Result<Vec<String>, String> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT path FROM roots").map_err(err)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(err)
    }
    pub fn offline(&self) -> bool {
        self.db()
            .ok()
            .and_then(|db| {
                db.query_row(
                    "SELECT value FROM docs WHERE kind='offline' AND id='main'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
            })
            .as_deref()
            != Some("false")
    }
    pub fn set_offline(&self, offline: bool) -> Result<(), String> {
        self.db()?
            .execute(
                "INSERT OR REPLACE INTO docs VALUES('offline','main',?)",
                [offline.to_string()],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn sample(&self, value: &Value) -> Result<(), String> {
        let db = self.db()?;
        db.execute(
            "INSERT OR REPLACE INTO samples VALUES(?,?)",
            params![value["at"].as_i64(), value.to_string()],
        )
        .map_err(err)?;
        db.execute(
            "DELETE FROM samples WHERE at<?",
            [value["at"].as_i64().unwrap_or_default() - 86_400_000],
        )
        .map_err(err)?;
        Ok(())
    }
    pub fn call(&self, op: &str, data: &Value) -> Result<Value, String> {
        let db = self.db()?;
        if op == "db.read" {
            let mut out = json!({"settings":{},"chat":{},"project":{},"run":{}});
            let mut stmt = db
                .prepare("SELECT kind,id,value FROM docs WHERE kind!='offline'")
                .map_err(err)?;
            let mut rows = stmt.query([]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let (kind, id, s): (String, String, String) = (
                    row.get(0).map_err(err)?,
                    row.get(1).map_err(err)?,
                    row.get(2).map_err(err)?,
                );
                out[&kind][&id] = serde_json::from_str(&s)
                    .map_err(|e| format!("Ошибка чтения записи {id}: {e}"))?;
            }
            return Ok(out);
        }
        if op == "db.samples" {
            let limit = data["limit"].as_i64().unwrap_or(300).clamp(1, 86400);
            let mut stmt = db
                .prepare("SELECT value FROM samples ORDER BY at DESC LIMIT ?")
                .map_err(err)?;
            let mut rows = stmt.query([limit]).map_err(err)?;
            let mut values: Vec<Value> = Vec::new();
            while let Some(row) = rows.next().map_err(err)? {
                let s: String = row.get(0).map_err(err)?;
                values.push(serde_json::from_str(&s).map_err(|e| e.to_string())?)
            }
            values.reverse();
            return Ok(Value::Array(values));
        }
        let kind = data["kind"].as_str().unwrap_or_default();
        let id = data["id"].as_str().unwrap_or_default();
        if !matches!(kind, "settings" | "chat" | "project" | "run") || id.is_empty() {
            return Err("Неверная запись".into());
        }
        match op {
            "db.save" if data["value"].is_object() => {
                db.execute(
                    "INSERT OR REPLACE INTO docs VALUES(?,?,?)",
                    params![kind, id, data["value"].to_string()],
                )
                .map_err(err)?;
            }
            "db.remove" if kind == "project" => {
                let tx = db.unchecked_transaction().map_err(err)?;
                let root: Option<String> = tx.query_row(
                    "SELECT json_extract(value,'$.root') FROM docs WHERE kind='project' AND id=?",
                    [id], |r| r.get(0)
                ).optional().map_err(err)?;
                tx.execute("DELETE FROM docs WHERE kind='project' AND id=?", [id])
                    .map_err(err)?;
                tx.execute(
                    "UPDATE docs SET value=json_remove(value,'$.project')
                    WHERE kind='chat' AND json_extract(value,'$.project')=?",
                    [id],
                )
                .map_err(err)?;
                let revoke = if let Some(root) = root {
                    let removed = tx.execute("DELETE FROM roots WHERE path=?1 AND NOT EXISTS
                        (SELECT 1 FROM docs WHERE kind='project' AND json_extract(value,'$.root')=?1)",
                        [&root]).map_err(err)?;
                    (removed != 0).then_some(root)
                } else {
                    None
                };
                tx.commit().map_err(err)?;
                if let Some(root) = revoke {
                    crate::workspace::revoke(&root);
                }
            }
            "db.remove" => {
                db.execute("DELETE FROM docs WHERE kind=? AND id=?", [kind, id])
                    .map_err(err)?;
            }
            _ => return Err("Неизвестная операция с данными".into()),
        }
        Ok(Value::Null)
    }
}
fn err(e: rusqlite::Error) -> String {
    format!("Ошибка SQLite: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forget_project_preserves_files_chats_and_profiles() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&root).unwrap();
        let marker = root.join("keep.txt");
        std::fs::write(&marker, "keep").unwrap();
        let path = root.join("db.sqlite");
        let prefs =
            json!({"profiles":{"model":{"backend":"mixed","layers":8,"threads":5,"context":4096}}});
        {
            let db = Store::open(&path).unwrap();
            db.root(root.to_str().unwrap()).unwrap();
            for (kind, id, value) in [
                ("project", "p", json!({"root":root})),
                (
                    "chat",
                    "a",
                    json!({"project":"p","messages":["hello"],"draft":"next"}),
                ),
                ("chat", "b", json!({"project":"other"})),
                ("settings", "main", prefs.clone()),
            ] {
                db.call("db.save", &json!({"kind":kind,"id":id,"value":value}))
                    .unwrap();
            }
            db.call("db.remove", &json!({"kind":"project","id":"p"}))
                .unwrap();
        }
        {
            let db = Store::open(&path).unwrap();
            assert!(db.roots().unwrap().is_empty());
            let data = db.call("db.read", &Value::Null).unwrap();
            assert_eq!(data["project"], json!({}));
            assert_eq!(
                data["chat"]["a"],
                json!({"messages":["hello"],"draft":"next"})
            );
            assert_eq!(data["chat"]["b"]["project"], "other");
            assert_eq!(data["settings"]["main"], prefs);
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), "keep");
        }
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn restart() {
        let path = std::env::temp_dir().join(format!("bc-{}.sqlite", uuid::Uuid::new_v4()));
        let mut doc = json!({"kind":"chat","id":"abc","value":{"title":"Диалог","text":"Привет"}});
        {
            let db = Store::open(&path).unwrap();
            assert!(db.offline());
            db.call("db.save", &doc).unwrap();
            doc["value"]["text"] = json!("Тест");
            db.call("db.save", &doc).unwrap();
            db.set_offline(false).unwrap();
            db.sample(&json!({"at":234,"ram":123})).unwrap();
            db.root("test").unwrap();
        }
        {
            let db = Store::open(&path).unwrap();
            assert!(!db.offline());
            assert_eq!(
                db.call("db.read", &Value::Null).unwrap()["chat"]["abc"],
                doc["value"]
            );
            assert_eq!(db.call("db.samples", &Value::Null).unwrap()[0]["ram"], 123);
            assert_eq!(db.roots().unwrap(), ["test"]);
            db.call("db.remove", &doc).unwrap();
            assert!(db.call("db.read", &Value::Null).unwrap()["chat"]["abc"].is_null());
        }
        std::fs::remove_file(path).unwrap()
    }
}
