use crate::{engine, monitor, providers, storage::Store, workspace};
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{AppHandle, Manager, RunEvent};

static OFFLINE: AtomicBool = AtomicBool::new(true);
static CHANGE_NETWORK: Mutex<()> = Mutex::new(());

pub(crate) fn local_only(path: &std::path::Path) -> Result<(), String> {
    use std::{
        os::windows::fs::MetadataExt,
        path::{Component, Prefix},
    };
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT};
    let mut parts = path.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) if path.is_absolute() => match p.kind() {
            Prefix::Disk(d) => d,
            _ => return Err("Выберите файл на локальном диске".into()),
        },
        _ => return Err("Выберите локальный файл или папку".into()),
    };
    let letter = [u16::from(drive), 58, 92, 0];
    if !matches!(unsafe { GetDriveTypeW(letter.as_ptr()) }, 2 | 3 | 6) {
        return Err("Сетевые диски не поддерживаются".into());
    }
    let mut current = std::path::PathBuf::new();
    for (i, part) in path.components().enumerate() {
        current.push(part);
        if i < 2 {
            continue;
        }
        if !matches!(part, Component::Normal(name) if !name.to_string_lossy().contains(':')) {
            return Err("Некорректный путь".into());
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err("Откройте локальный путь без ссылок и перенаправлений".into())
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}
fn pick(app: &AppHandle, kind: &str) -> Result<Value, String> {
    let f = rfd::FileDialog::new();
    if kind == "skill" {
        use std::{
            io::Read,
            os::windows::fs::{MetadataExt, OpenOptionsExt},
        };
        let Some(dir) = f.set_title("Выберите папку с SKILL.md").pick_folder() else {
            return Ok(Value::Null);
        };
        let path = dir.join("SKILL.md");
        for entry in path.ancestors() {
            if std::fs::symlink_metadata(entry)
                .map_err(|_| "Проверьте папку и наличие SKILL.md.")?
                .file_attributes()
                & 0x400
                != 0
            {
                return Err("Для навыка выберите обычную папку без ссылок.".into());
            }
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x00200000)
            .open(&path)
            .map_err(|_| "Не удалось открыть SKILL.md.")?;
        let meta = file
            .metadata()
            .map_err(|_| "Не удалось проверить файл навыка.")?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err("Нужен обычный файл SKILL.md.".into());
        }
        let mut text = String::new();
        file.take(65537)
            .read_to_string(&mut text)
            .map_err(|_| "Ожидается UTF-8 в SKILL.md.")?;
        if text.len() > 65536 || text.contains('\0') || text.trim().is_empty() {
            return Err("Поддерживаются текстовые навыки до 64 КиБ.".into());
        }
        return Ok(
            json!({"text":text,"name":dir.file_name().unwrap_or_default().to_string_lossy()}),
        );
    }
    if kind == "attachments" {
        let mut files = vec![];
        let mut size = 0;
        for path in f
            .set_title("Добавить файлы")
            .pick_files()
            .unwrap_or_default()
        {
            local_only(&path)?;
            let info = path.metadata().map_err(|e| e.to_string())?;
            size += info.len();
            if !info.is_file() || size > 12 * 1024 * 1024 {
                return Err("Размер вложений ограничен 12 МБ на выборку".into());
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
            let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                Some("image/png")
            } else if bytes.starts_with(&[255, 216, 255]) {
                Some("image/jpeg")
            } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
                Some("image/webp")
            } else if bytes.starts_with(b"GIF8") {
                Some("image/gif")
            } else {
                None
            };
            files.push(if let Some(mime)=mime {
                json!({"name":name,"image":format!("data:{mime};base64,{}",base64::engine::general_purpose::STANDARD.encode(bytes))})
            }else{
                let text=String::from_utf8(bytes).map_err(|_|format!("{name} — нужен текстовый файл UTF-8 или изображение"))?;
                if text.contains('\0'){return Err(format!("Двоичный файл {name} не поддерживается"))}
                json!({"name":name,"content":text})
            });
        }
        return Ok(Value::Array(files));
    }
    let path = match kind {
        "project" => f.set_title("Открыть папку проекта").pick_folder(),
        "models" => f.set_title("Папка с локальными моделями").pick_folder(),
        "model" => f
            .set_title("Импорт модели")
            .add_filter("Модели GGUF", &["gguf"])
            .pick_file(),
        _ => return Err("Неизвестный тип файла".into()),
    };
    let Some(path) = path else {
        return Ok(Value::Null);
    };
    local_only(&path)?;
    let root = path.to_string_lossy().to_string();
    if kind == "project" {
        workspace::authorize(&root)?;
        app.state::<Store>().root(&root)?;
    }
    Ok(json!(root))
}
fn save_file(data: Value) -> Result<Value, String> {
    let ext = match data["format"].as_str() {
        Some("csv") => "csv",
        Some("md") => "md",
        _ => "json",
    };
    let Some(path) = rfd::FileDialog::new()
        .set_title("Сохранить экспорт")
        .set_file_name(format!("Black Core.{ext}"))
        .add_filter("Экспорт", &[ext])
        .save_file()
    else {
        return Ok(Value::Null);
    };
    local_only(&path)?;
    if path.extension().and_then(|s| s.to_str()) != Some(ext) {
        return Err(format!("Выберите файл .{ext}"));
    }
    let body = data["content"].as_str().ok_or("Нет данных")?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(json!(path))
}

fn stop_tasks() {
    crate::backup::cancel();
    providers::cancel_all();
    engine::cancel_download();
    engine::cancel_web();
    workspace::stop_all();
}

// The WebView can only select a predefined page, never a URL or parameters.
fn provider_page(op: &str) -> Result<Value, String> {
    use std::ptr::null;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    if is_offline() {
        return Err("Сначала выключите офлайн-режим.".into());
    }
    let url = match op {
        "nvidia.keys" => "https://build.nvidia.com/settings/api-keys",
        "openrouter.keys" => "https://openrouter.ai/settings/keys",
        "groq.keys" => "https://console.groq.com/keys",
        "groq.limits" => "https://console.groq.com/settings/limits",
        _ => return Err("Неизвестная страница провайдера.".into()),
    };
    let wide: Vec<_> = url.encode_utf16().chain([0]).collect();
    // SAFETY: Both strings are null-terminated and valid for this call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::core::w!("open"),
            wide.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(format!("Откройте {url} в браузере."));
    }
    Ok(Value::Null)
}

#[tauri::command]
async fn rpc(app: AppHandle, op: String, data: Value) -> Result<Value, String> {
    let offline = OFFLINE.load(Ordering::SeqCst);
    if op.starts_with("ai.") {
        return providers::call(&app, &op, data, offline).await;
    }
    if op.starts_with("engine.") {
        return engine::call(&app, &op, data, offline).await;
    }
    if op.starts_with("ws.") {
        return workspace::call(&app, &op, data, offline).await;
    }
    if op.starts_with("backup.") {
        return crate::backup::call(app, op, data).await;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Store>();
        match op.as_str() {
            "db.read" => {
                let mut out = db.call(&op, &data)?;
                out["offline"] = json!(OFFLINE.load(Ordering::SeqCst));
                Ok(out)
            }
            "network" => {
                let _guard = CHANGE_NETWORK
                    .lock()
                    .map_err(|_| "Не удалось изменить режим сети")?;
                let value = data["offline"]
                    .as_bool()
                    .ok_or("Укажите режим подключения")?;
                if value {
                    OFFLINE.store(true, Ordering::SeqCst);
                    stop_tasks()
                }
                db.set_offline(value)?;
                OFFLINE.store(value, Ordering::SeqCst);
                Ok(json!(value))
            }
            "monitor" => {
                let sample = monitor::sample();
                db.sample(&sample)?;
                Ok(sample)
            }
            "nvidia.keys" | "openrouter.keys" | "groq.keys" | "groq.limits" => provider_page(&op),
            "pick" => pick(&app, data["kind"].as_str().unwrap_or_default()),
            "export" => save_file(data),
            _ if op.starts_with("db.") => db.call(&op, &data),
            _ => Err("Неизвестная команда".to_string()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
pub fn run() {
    crate::tls_init();
    let app = tauri::Builder::default()
        .setup(|app| {
            let dir = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let db = Store::open(&dir.join("black-core.sqlite3"))?;
            OFFLINE.store(db.offline(), Ordering::SeqCst);
            let roots = db.roots().map_err(std::io::Error::other)?;
            for root in roots {
                if local_only(std::path::Path::new(&root)).is_ok() {
                    let _ = workspace::authorize(&root);
                }
            }
            app.manage(db);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![rpc])
        .build(tauri::generate_context!())
        .expect("Не удалось запустить Black Core");
    app.run(|_, event| {
        if let RunEvent::Exit = event {
            stop_tasks();
            engine::shutdown();
        }
    });
}

pub(crate) fn is_offline() -> bool {
    OFFLINE.load(Ordering::SeqCst)
}
