//! Project I/O. Only a native folder picker can grant a root. Neither model
//! output nor the file viewer is allowed to execute project code.
mod checkpoints;
mod context;
mod files;
mod git;
mod scratch;
mod terminal;
pub use terminal::stop_all;
#[cfg(test)]
mod tests;

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use tauri::{Emitter, Manager};

type Res<T> = Result<T, String>;
static ROOTS: LazyLock<Mutex<HashMap<String, PathBuf>>> = LazyLock::new(Default::default);
static CHANGE: Mutex<()> = Mutex::new(());
const BUSY: &str = "Состояние проекта недоступно. Перезапустите приложение.";
const PICK: &str = "Подтвердите доступ, повторно выбрав папку проекта.";

fn failure(e: impl std::fmt::Display) -> String {
    format!("Ошибка работы с проектом. {e}")
}

pub fn authorize(root: &str) -> Res<()> {
    let path = files::canonical_root(root)?;
    ROOTS
        .lock()
        .map_err(|_| BUSY)?
        .insert(root.to_owned(), path);
    Ok(())
}

pub fn revoke(root: &str) {
    if let Some(path) = ROOTS.lock().unwrap_or_else(|e| e.into_inner()).remove(root) {
        context::clear(&path);
    }
}

fn authorized(root: &str) -> Res<PathBuf> {
    let pinned = ROOTS
        .lock()
        .map_err(|_| BUSY)?
        .get(root)
        .cloned()
        .ok_or(PICK)?;
    if files::canonical_root(root)? != pinned {
        return Err(PICK.into());
    }
    Ok(pinned)
}

fn field<'a>(input: &'a Value, key: &str) -> Res<&'a str> {
    input[key]
        .as_str()
        .ok_or_else(|| format!("Не задан параметр «{key}»."))
}

fn action_db(path: &Path) -> Res<Connection> {
    let db = Connection::open(path).map_err(failure)?;
    db.execute_batch(
        "PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS actions (
            id INTEGER PRIMARY KEY,
            root TEXT NOT NULL, kind TEXT NOT NULL, path TEXT NOT NULL,
            original TEXT, updated TEXT, status TEXT NOT NULL,
            undo_of INTEGER, at INTEGER NOT NULL DEFAULT (unixepoch())
        );
        CREATE INDEX IF NOT EXISTS action_project ON actions (root,id);",
    )
    .map_err(failure)?;
    Ok(db)
}

fn history(db: &Connection, root: &str) -> Res<Value> {
    let mut stmt = db
        .prepare(
            "SELECT id, kind, path, status, at FROM actions
        WHERE root=?1 ORDER BY id DESC LIMIT 100",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map([root], |r| {
            Ok(json!({
                "id":r.get::<_,i64>(0)?, "kind":r.get::<_,String>(1)?,
                "path":r.get::<_,String>(2)?, "status":r.get::<_,String>(3)?,
                "at": r.get::<_,i64>(4)?
            }))
        })
        .map_err(failure)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failure)?;
    Ok(Value::Array(rows))
}

// Journal before writing. If a process stops between write and commit, reconcile
// only exact matches. A third state never triggers an automatic overwrite.
fn reconcile(db: &mut Connection, key: &str, root: &Path) -> Res<()> {
    let mut stmt = db
        .prepare(
            "SELECT id,path,original,updated,undo_of FROM actions
        WHERE root=?1 AND status='pending'",
        )
        .map_err(failure)?;
    let pending = stmt
        .query_map([key], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(failure)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failure)?;
    drop(stmt);
    for (id, path, before, after, undo) in pending {
        let current = files::read(root, &path);
        let status = match current {
            Ok(text) if text == after => "ok",
            Ok(text) if text == before => "failed",
            _ => "conflict",
        };
        let tx = db.transaction().map_err(failure)?;
        tx.execute(
            "UPDATE actions SET status=?1 WHERE id=?2",
            params![status, id],
        )
        .map_err(failure)?;
        if status == "ok" {
            if let Some(parent) = undo {
                tx.execute(
                    "UPDATE actions SET status='undone' WHERE id=?1 AND root=?2",
                    params![parent, key],
                )
                .map_err(failure)?;
            }
        }
        tx.commit().map_err(failure)?;
    }
    Ok(())
}

fn edit(db: &mut Connection, root: &Path, op: &str, input: &Value) -> Res<Value> {
    let key = root.to_str().ok_or(PICK)?;
    reconcile(db, key, root)?;
    if op == "ws.history" {
        return history(db, key);
    }
    let (path, original, updated, undo) = match op {
        "ws.undo" | "ws.inspect" => {
            let id = input["id"].as_i64().ok_or("Не указана запись истории.")?;
            let (path, updated, original) = db
                .query_row(
                    "SELECT path, original, updated FROM actions WHERE id=?1 AND root=?2
                 AND undo_of IS NULL AND status='ok' AND kind IN ('create','edit','delete')",
                    params![id, key],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .map_err(|_| "Эту операцию уже нельзя отменить.")?;
            (path, original, updated, Some(id))
        }
        "ws.apply" => {
            let path = files::clean(field(input, "path")?)?;
            let text = |name| match input.get(name) {
                Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => {
                    files::validate(s)?;
                    Ok(Some(s.clone()))
                }
                _ => Err("Нужны обе версии файла.".to_owned()),
            };
            (path, text("original")?, text("updated")?, None)
        }
        _ => return Err("Неизвестная операция с проектом.".into()),
    };
    if original == updated {
        return Err("Версии файла совпадают.".into());
    }
    if files::read(root, &path)? != original {
        return Err("Файл изменился после просмотра. Внешние изменения сохранены.".into());
    }
    if op == "ws.inspect" {
        return Ok(json!({"path":path,"original":original,"updated":updated,"undo":undo}));
    }
    if input["confirmed"] != true || (updated.is_none() && input["deleteConfirmed"] != true) {
        return Err("Подтвердите изменение файла после просмотра сравнения.".into());
    }
    let kind = if undo.is_some() {
        "undo"
    } else if original.is_none() {
        "create"
    } else if updated.is_none() {
        "delete"
    } else {
        "edit"
    };
    db.execute(
        "INSERT INTO actions(root,kind,path,original,updated,status,undo_of)
        VALUES (?1,?2,?3,?4,?5,'pending',?6)",
        params![key, kind, path, original, updated, undo],
    )
    .map_err(failure)?;
    let id = db.last_insert_rowid();
    if let Err(e) = files::replace(root, &path, original.as_deref(), updated.as_deref()) {
        db.execute("UPDATE actions SET status='failed' WHERE id=?1", [id])
            .map_err(failure)?;
        return Err(e);
    }
    reconcile(db, key, root)?;
    let status: String = db
        .query_row("SELECT status FROM actions WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .map_err(failure)?;
    if status != "ok" {
        return Err("Проверка результата записи не пройдена. Просмотрите файл.".into());
    }
    db.execute(
        "DELETE FROM actions WHERE root=?1 AND id NOT IN
        (SELECT id FROM actions WHERE root=?1 ORDER BY id DESC LIMIT 100)",
        [key],
    )
    .map_err(failure)?;
    Ok(json!({"id":id}))
}

fn dispatch(
    root: &Path,
    dbpath: &Path,
    op: &str,
    data: &Value,
    offline: bool,
    output: impl Fn(&str),
) -> Res<Value> {
    match op {
        "ws.context" | "ws.agentSearch" | "ws.agentTree" => context::select(root, data, op),
        "ws.agentRead" => context::read(root, data),
        "ws.applyGroup" | "ws.checkpoints" | "ws.inspectGroup" | "ws.undoGroup" => {
            let _guard = CHANGE.lock().map_err(|_| BUSY)?;
            checkpoints::call(&mut action_db(dbpath)?, root, op, data)
        }
        "ws.git" => git::inspect(root),
        "ws.tree" => files::tree(root, data["path"].as_str().unwrap_or("")),
        "ws.search" => files::search(root, field(data, "query")?),
        "ws.read" => {
            let path = files::clean(field(data, "path")?)?;
            let original = files::read(root, &path)?;
            Ok(json!({"path":path, "original":original}))
        }
        "ws.run" => {
            if data["confirmed"] != true {
                return Err("Сначала подтвердите запуск команды.".into());
            }
            let cmd = field(data, "command")?;
            let id = field(data, "id")?;
            let key = root.to_str().ok_or(PICK)?;
            let db = action_db(dbpath)?;
            let job = terminal::prepare(root, cmd, offline)?;
            db.execute(
                "INSERT INTO actions(root,kind,path,status) VALUES (?1,'run',?2,'running')",
                params![key, cmd],
            )
            .map_err(failure)?;
            let rowid = db.last_insert_rowid();
            let result = terminal::run(root, id, job, data, output);
            let status = if result.as_ref().is_ok_and(|r| r["ok"] == true) {
                "ok"
            } else {
                "failed"
            };
            db.execute(
                "UPDATE actions SET status=?1 WHERE id=?2",
                params![status, rowid],
            )
            .map_err(failure)?;
            result
        }
        "ws.stop" => terminal::stop(root, field(data, "id")?),
        _ => {
            let _guard = CHANGE.lock().map_err(|_| BUSY)?;
            edit(&mut action_db(dbpath)?, root, op, data)
        }
    }
}

pub async fn call(app: &tauri::AppHandle, op: &str, data: Value, offline: bool) -> Res<Value> {
    let dbdir = app.path().app_local_data_dir().map_err(failure)?;
    let app = app.clone();
    let op = op.to_owned();
    tokio::task::spawn_blocking(move || {
        let root = authorized(field(&data, "root")?)?;
        std::fs::create_dir_all(&dbdir).map_err(failure)?;
        dispatch(
            &root,
            &dbdir.join("workspace.sqlite"),
            &op,
            &data,
            offline,
            |text| {
                let _ = app.emit("ws-log", json!({"id":data["id"], "text":text}));
            },
        )
    })
    .await
    .map_err(failure)?
}
