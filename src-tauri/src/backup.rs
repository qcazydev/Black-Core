//! Backup operations use native pickers. No archive or IPC parameter grants filesystem access.
mod archive;
mod data;
#[cfg(test)]
mod tests;

use crate::{app::local_only, storage::Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

type Res<T> = Result<T, String>;
const INVALID: &str = "Архив повреждён или содержит неподдерживаемые данные.";
const STALE: &str = "Данные изменились с момента проверки. Откройте архив заново.";
const SECTIONS: [&str; 5] = ["chats", "projects", "profiles", "skills", "settings"];
static CANCEL: AtomicBool = AtomicBool::new(false);
static BUSY: Mutex<()> = Mutex::new(());
static PREVIEW: Mutex<Option<Preview>> = Mutex::new(None);

fn err(e: impl std::fmt::Display) -> String {
    format!("Ошибка резервного копирования. {e}")
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub(crate) fn cancel() {
    CANCEL.store(true, Ordering::Release);
}
fn check() -> Res<()> {
    if CANCEL.load(Ordering::Acquire) {
        return Err("Операция отменена.".into());
    }
    Ok(())
}

#[derive(Default)]
struct Progress<'a> {
    app: Option<&'a AppHandle>,
    done: u64,
    total: u64,
    at: Option<Instant>,
}
impl Progress<'_> {
    fn tick(&mut self, n: u64) -> Res<()> {
        check()?;
        self.done += n;
        if let Some(app) = self.app {
            if self.done == self.total || self.at.is_none_or(|t| t.elapsed().as_millis() > 200) {
                let _ = app.emit(
                    "backup-progress",
                    json!({"done":self.done,"total":self.total}),
                );
                self.at = Some(Instant::now());
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Selection {
    sections: BTreeSet<String>,
    groups: BTreeSet<String>,
    replace: bool,
    confirmed: bool,
}
impl Selection {
    fn includes(&self, section: &str) -> bool {
        self.sections.contains(section)
    }
    fn parse(value: Value) -> Res<Self> {
        let options: Self = serde_json::from_value(value).map_err(err)?;
        if options
            .sections
            .iter()
            .any(|key| !SECTIONS.contains(&key.as_str()))
            || options.sections.is_empty() && options.groups.is_empty()
        {
            return Err("Выберите данные для копирования.".into());
        }
        Ok(options)
    }
}

struct Preview {
    token: String,
    path: PathBuf,
    hash: [u8; 32],
    current: [u8; 32],
    bindable: BTreeSet<String>,
    bindings: BTreeMap<String, String>,
}

fn perform(app: &AppHandle, op: &str, data: Value) -> Res<Value> {
    let _guard = BUSY
        .try_lock()
        .map_err(|_| "Операция с архивом уже выполняется.")?;
    CANCEL.store(false, Ordering::Release);
    let store = app.state::<Store>();
    let mut progress = Progress {
        app: Some(app),
        ..Default::default()
    };
    let picker = || rfd::FileDialog::new().add_filter("Резервная копия Black Core", &["bcbackup"]);
    let token = data["token"].as_str().unwrap_or_default().to_owned();
    match op {
        "backup.inventory" => archive::inventory(&data::snapshot(&store)?),
        "backup.create" => {
            let options = Selection::parse(data)?;
            let Some(path) = picker()
                .set_title("Сохранить резервную копию")
                .set_file_name(format!("Black Core {}.bcbackup", now()))
                .save_file()
            else {
                return Ok(Value::Null);
            };
            let snapshot = data::snapshot(&store)?;
            archive::create(&path, &snapshot, &options, &mut progress)
        }
        "backup.preview" => {
            let Some(path) = picker().set_title("Проверить резервную копию").pick_file()
            else {
                return Ok(Value::Null);
            };
            let (mut file, manifest, hash) = archive::open(&path)?;
            archive::transfer(&mut file, &manifest, None, &mut progress)?;
            let snapshot = data::snapshot(&store)?;
            let next = Preview {
                token: Uuid::new_v4().to_string(),
                path,
                hash,
                current: snapshot.digest,
                bindable: data::unbound(&manifest, &snapshot),
                bindings: BTreeMap::new(),
            };
            let reply = data::preview(&next, &manifest, &snapshot);
            *PREVIEW.lock().map_err(err)? = Some(next);
            Ok(reply)
        }
        "backup.bind" => {
            let id = data["project"].as_str().ok_or(INVALID)?;
            let mut slot = PREVIEW.lock().map_err(err)?;
            let preview = slot
                .as_mut()
                .filter(|v| v.token == token && v.bindable.contains(id))
                .ok_or(STALE)?;
            let Some(root) = rfd::FileDialog::new()
                .set_title("Выберите папку для привязки проекта")
                .pick_folder()
            else {
                return Ok(Value::Null);
            };
            local_only(&root)?;
            if root.parent().is_none() || !root.is_dir() {
                return Err("Укажите отдельную папку проекта.".into());
            }
            let root = root.to_str().ok_or(INVALID)?.to_string();
            preview.bindings.insert(id.to_owned(), root.clone());
            Ok(json!(root))
        }
        "backup.restore" => {
            let options = Selection::parse(data)?;
            if !options.confirmed {
                return Err("Подтвердите восстановление.".into());
            }
            let mut slot = PREVIEW.lock().map_err(err)?;
            let preview = slot.as_ref().filter(|v| v.token == token).ok_or(STALE)?;
            let (mut file, manifest, hash) = archive::open(&preview.path)?;
            if hash != preview.hash {
                return Err(STALE.into());
            }
            let folder = if options.groups.is_empty() {
                None
            } else {
                let Some(folder) = rfd::FileDialog::new()
                    .set_title("Где создать новую папку с файлами копии?")
                    .pick_folder()
                else {
                    return Ok(Value::Null);
                };
                Some(folder)
            };
            let reply = restore(
                &store,
                preview,
                &options,
                &mut file,
                &manifest,
                folder.as_deref(),
                &mut progress,
            )?;
            *slot = None;
            Ok(reply)
        }
        _ => Err("Неизвестная операция с резервной копией.".into()),
    }
}

fn restore(
    store: &Store,
    preview: &Preview,
    options: &Selection,
    file: &mut File,
    manifest: &archive::Manifest,
    folder: Option<&Path>,
    progress: &mut Progress,
) -> Res<Value> {
    if options
        .sections
        .iter()
        .any(|s| manifest.data.get(s).is_none())
        || options
            .groups
            .iter()
            .any(|id| !manifest.groups.iter().any(|g| &g.id == id))
    {
        return Err(INVALID.into());
    }
    let mut output = archive::Output::new(folder, options, manifest)?;
    archive::transfer(file, manifest, Some((&mut output, options)), progress)?;
    check()?;
    let result = data::apply(store, preview, options, manifest, &output)?;
    output.committed = true;
    Ok(result)
}

pub async fn call(app: AppHandle, op: String, data: Value) -> Res<Value> {
    if op == "backup.cancel" {
        cancel();
        return Ok(Value::Null);
    }
    tauri::async_runtime::spawn_blocking(move || perform(&app, &op, data))
        .await
        .map_err(err)?
}
