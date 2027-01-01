//! Group editing. Journal both versions in one transaction before touching any
//! source. A crashed process never gets to replay a write unattended.
use super::{context, failure, field, files, Res};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;

const LIMIT: usize = 64;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
struct Change {
    path: String,
    original: Option<String>,
    updated: Option<String>,
}

fn init(db: &Connection) -> Res<()> {
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         CREATE TABLE IF NOT EXISTS checkpoints(
            id INTEGER PRIMARY KEY, root TEXT NOT NULL, status TEXT NOT NULL,
            at INTEGER NOT NULL DEFAULT (unixepoch())
         );
         CREATE INDEX IF NOT EXISTS checkpoint_project ON checkpoints(root,id);
         CREATE TABLE IF NOT EXISTS checkpoint_files(
            checkpoint INTEGER NOT NULL REFERENCES checkpoints(id) ON DELETE CASCADE,
            path TEXT NOT NULL, original TEXT, updated TEXT, state TEXT NOT NULL,
            PRIMARY KEY(checkpoint,path)
         );",
    )
    .map_err(failure)
}

fn parse_changes(root: &Path, input: &Value) -> Res<Vec<Change>> {
    let list = input["changes"]
        .as_array()
        .filter(|v| (1..=LIMIT).contains(&v.len()))
        .ok_or("Выберите от 1 до 64 файлов для контрольной точки.")?;
    let mut total = 0;
    let mut paths: Vec<String> = Vec::new();
    let mut policy = context::Policy::new(input)?;
    list.iter().map(|item| {
        let path = files::clean(field(item, "path")?)?;
        let normalized = path.to_lowercase();
        if paths.iter().any(|p| p == &normalized || p.starts_with(&format!("{normalized}/"))
            || normalized.starts_with(&format!("{p}/"))) {
            return Err("Указаны повторяющиеся или пересекающиеся пути.".into());
        }
        paths.push(normalized);
        let mut read = |key| -> Res<Option<String>> {
            match item.get(key) {
                Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => {
                    files::validate(text)?;
                    total += text.len();
                    if total > MAX_BYTES {
                        return Err("Объём версий в группе превышает 8 МиБ.".into());
                    }
                    Ok(Some(text.clone()))
                }
                _ => Err("Нужны обе версии файла.".into()),
            }
        };
        let original = read("original")?;
        let updated = read("updated")?;
        if original == updated {
            return Err(format!("В файле {path} нет изменений."));
        }
        if !policy.allows(root, &path, false)?
            || [original.as_deref(), updated.as_deref()].into_iter().flatten().any(context::is_sensitive) {
            return Err(format!("Файл {path} исключён из правок агента. Проверьте путь, исключения и наличие секретов."));
        }
        Ok(Change { path, original, updated })
    }).collect()
}

fn validate(root: &Path, changes: &[Change]) -> Res<()> {
    for change in changes {
        if files::read(root, &change.path)? != change.original {
            return Err(format!(
                "Конфликт в файле {}. Изменения вне Black Core сохранены.",
                change.path
            ));
        }
    }
    Ok(())
}

fn confirm(input: &Value, changes: &[Change]) -> Res<()> {
    if input["confirmed"] != true {
        return Err("Подтвердите изменения после сравнения версий.".into());
    }
    if changes.iter().any(|c| c.updated.is_none()) && input["deleteConfirmed"] != true {
        return Err("Отдельно подтвердите удаление файлов.".into());
    }
    Ok(())
}

fn save(db: &mut Connection, key: &str, changes: &[Change]) -> Res<i64> {
    let tx = db.transaction().map_err(failure)?;
    tx.execute(
        "INSERT INTO checkpoints(root,status) VALUES (?1,'pending')",
        [key],
    )
    .map_err(failure)?;
    let id = tx.last_insert_rowid();
    for change in changes {
        tx.execute(
            "INSERT INTO checkpoint_files(checkpoint,path,original,updated,state)
             VALUES (?1,?2,?3,?4,'before')",
            params![id, change.path, change.original, change.updated],
        )
        .map_err(failure)?;
    }
    // Never prune a subset of a group, or any unfinished group.
    tx.execute(
        "DELETE FROM checkpoints WHERE root=?1 AND status IN ('ok','undone','failed')
         AND id NOT IN (SELECT id FROM checkpoints WHERE root=?1 ORDER BY id DESC LIMIT 100)",
        [key],
    )
    .map_err(failure)?;
    tx.commit().map_err(failure)?;
    Ok(id)
}

fn state(db: &Connection, id: i64, path: &str, value: &str) -> Res<()> {
    db.execute(
        "UPDATE checkpoint_files SET state=?1 WHERE checkpoint=?2 AND path=?3",
        params![value, id, path],
    )
    .map_err(failure)?;
    Ok(())
}

fn status(db: &Connection, id: i64, value: &str) -> Res<()> {
    db.execute(
        "UPDATE checkpoints SET status=?1 WHERE id=?2",
        params![value, id],
    )
    .map_err(failure)?;
    Ok(())
}

fn resolve(db: &Connection, root: &Path, id: i64, undoing: bool) -> Res<()> {
    let mut stmt = db
        .prepare("SELECT path,original,updated,state FROM checkpoint_files WHERE checkpoint=?1")
        .map_err(failure)?;
    let rows = stmt
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(failure)?;
    let mut before = 0;
    let mut after = 0;
    let mut conflict = false;
    for row in rows {
        let (path, original, updated, mut s) = row.map_err(failure)?;
        if s == "writing" {
            s = match files::read(root, &path) {
                Ok(content) if content == original => "before",
                Ok(content) if content == updated => "after",
                _ => "conflict",
            }
            .to_owned();
            state(db, id, &path, &s)?;
        }
        match s.as_str() {
            "before" => before += 1,
            "after" => after += 1,
            _ => conflict = true,
        }
    }
    status(
        db,
        id,
        if conflict {
            "conflict"
        } else if before == 0 {
            "ok"
        } else if after > 0 {
            "partial"
        } else if undoing {
            "undone"
        } else {
            "failed"
        },
    )
}

fn recover(db: &Connection, key: &str, root: &Path) -> Res<()> {
    let mut stmt = db
        .prepare(
            "SELECT id,status FROM checkpoints WHERE root=?1 AND status IN ('pending','undoing')",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map([key], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(failure)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failure)?;
    drop(stmt);
    for (id, phase) in rows {
        resolve(db, root, id, phase == "undoing")?;
    }
    Ok(())
}

fn apply(db: &Connection, root: &Path, id: i64, changes: &[Change], undo: bool) -> Res<Value> {
    let (from, to) = if undo {
        ("after", "before")
    } else {
        ("before", "after")
    };
    if undo {
        status(db, id, "undoing")?;
    }
    for (i, c) in changes.iter().enumerate() {
        state(db, id, &c.path, "writing")?;
        let written = files::replace(root, &c.path, c.original.as_deref(), c.updated.as_deref());
        if let Err(e) = written {
            state(db, id, &c.path, from)?;
            // Roll back only our own exact versions. Never overwrite a subsequent external save.
            let mut complete = true;
            for prev in changes[..i].iter().rev() {
                state(db, id, &prev.path, "writing")?;
                if files::replace(
                    root,
                    &prev.path,
                    prev.updated.as_deref(),
                    prev.original.as_deref(),
                )
                .is_ok()
                {
                    state(db, id, &prev.path, from)?;
                } else {
                    complete = false;
                }
            }
            resolve(db, root, id, undo)?;
            let info = if complete {
                "Применение группы отменено."
            } else {
                "Часть операций не удалось отменить. Проверьте контрольную точку и внешние изменения."
            };
            return Err(format!(
                "Контрольная точка №{id}, файл {}. {e} {info}",
                c.path
            ));
        }
        state(db, id, &c.path, to)?;
    }
    resolve(db, root, id, undo)?;
    Ok(json!({"id":id,"count":changes.len()}))
}

fn reverse(db: &Connection, key: &str, id: i64) -> Res<Vec<Change>> {
    let mut stmt = db
        .prepare(
            "SELECT f.path,f.updated,f.original FROM checkpoint_files f
         JOIN checkpoints c ON c.id=f.checkpoint WHERE c.id=?1 AND c.root=?2
         AND c.status IN ('ok','partial') AND f.state='after' ORDER BY f.rowid DESC",
        )
        .map_err(failure)?;
    let files = stmt
        .query_map(params![id, key], |r| {
            Ok(Change {
                path: r.get(0)?,
                original: r.get(1)?,
                updated: r.get(2)?,
            })
        })
        .map_err(failure)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(failure)?;
    if files.is_empty() {
        return Err("Эта контрольная точка недоступна для отката.".into());
    }
    Ok(files)
}

fn list(db: &Connection, key: &str) -> Res<Value> {
    let mut stmt = db.prepare(
        "SELECT c.id,c.at,c.status,f.path FROM checkpoints c
         JOIN checkpoint_files f ON c.id=f.checkpoint
         WHERE c.root=?1 AND c.id IN (SELECT id FROM checkpoints WHERE root=?1 ORDER BY id DESC LIMIT 100)
         ORDER BY c.id DESC,f.rowid"
    ).map_err(failure)?;
    let mut rows = stmt.query([key]).map_err(failure)?;
    let mut history: Vec<Value> = Vec::new();
    while let Some(row) = rows.next().map_err(failure)? {
        let id: i64 = row.get(0).map_err(failure)?;
        if !history.last().is_some_and(|v| v["id"] == id) {
            let at: i64 = row.get(1).map_err(failure)?;
            let status: String = row.get(2).map_err(failure)?;
            history.push(json!({"id":id,"at":at,"status":status,"paths":[],
                "canUndo":matches!(status.as_str(),"ok"|"partial")}));
        }
        let path: String = row.get(3).map_err(failure)?;
        history.last_mut().unwrap()["paths"]
            .as_array_mut()
            .unwrap()
            .push(path.into());
    }
    Ok(Value::Array(history))
}

pub(super) fn call(db: &mut Connection, root: &Path, op: &str, data: &Value) -> Res<Value> {
    init(db)?;
    let key = root.to_str().ok_or(super::PICK)?;
    recover(db, key, root)?;
    match op {
        "ws.applyGroup" => {
            let changes = parse_changes(root, data)?;
            confirm(data, &changes)?;
            validate(root, &changes)?;
            let id = save(db, key, &changes)?;
            apply(db, root, id, &changes, false)
        }
        "ws.checkpoints" => list(db, key),
        "ws.inspectGroup" | "ws.undoGroup" => {
            let id = data["id"].as_i64().ok_or("Не указана контрольная точка.")?;
            let changes = reverse(db, key, id)?;
            validate(root, &changes)?;
            if op == "ws.inspectGroup" {
                let rows: Vec<_> = changes
                    .iter()
                    .map(|c| {
                        json!({"path":c.path,
                    "original":c.original,"updated":c.updated})
                    })
                    .collect();
                return Ok(json!({"changes":rows}));
            }
            confirm(data, &changes)?;
            apply(db, root, id, &changes, true)
        }
        _ => Err("Неизвестная операция с контрольной точкой.".into()),
    }
}
