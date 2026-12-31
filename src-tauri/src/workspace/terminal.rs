use super::{failure, files, Res, BUSY};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

const LOG_LIMIT: usize = 256 * 1024;
static ACTIVE: Mutex<Option<(PathBuf, String, Arc<AtomicBool>)>> = Mutex::new(None);

pub fn stop_all() {
    if let Ok(guard) = ACTIVE.lock() {
        if let Some((_, _, cancel)) = &*guard {
            cancel.store(true, Ordering::Release)
        }
    }
}

pub(super) fn stop(root: &Path, id: &str) -> Res<Value> {
    if let Some((path, key, cancel)) = &*ACTIVE.lock().map_err(|_| BUSY)? {
        if path == root && key == id {
            cancel.store(true, Ordering::Release);
        }
    }
    Ok(Value::Null)
}

fn executable(root: &Path, name: &str) -> Res<PathBuf> {
    for folder in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        if !folder.is_absolute() || folder.to_string_lossy().starts_with("\\\\") {
            continue;
        }
        let Ok(path) = fs::canonicalize(folder.join(name)) else {
            continue;
        };
        if !path.starts_with(root) && path.is_file() {
            return Ok(path);
        }
    }
    Err(format!("В системном пути не найден {name}. Для этой команды нужен установленный инструмент проекта."))
}

pub(super) enum Task {
    Json,
    External(Box<Command>),
}

pub(super) fn prepare(root: &Path, name: &str, offline: bool) -> Res<Task> {
    if name == "check-json" {
        return Ok(Task::Json);
    }
    if offline {
        return Err("В автономном режиме запуск скриптов проекта запрещён. Они могут использовать интернет.".into());
    }
    let (binary, args): (&str, &[&str]) = match name {
        "node --test" => ("node.exe", &["--test"]),
        "cargo test --offline" => ("cargo.exe", &["test", "--offline"]),
        "cargo build --offline" => ("cargo.exe", &["build", "--offline"]),
        "python -I -m unittest discover" => ("python.exe", &["-I", "-m", "unittest", "discover"]),
        "npm test" => ("node.exe", &["test"]),
        "npm run build" => ("node.exe", &["run", "build"]),
        _ => return Err("Команда не входит в список разрешённых.".into()),
    };
    let bin = executable(root, binary)?;
    let mut command = Command::new(&bin);
    if name.starts_with("npm ") {
        let npm = bin
            .with_file_name("node_modules")
            .join("npm/bin/npm-cli.js");
        let npm = fs::canonicalize(npm).map_err(|_| "Не найден npm рядом с Node.js.")?;
        if npm.starts_with(root) {
            return Err("Путь к npm находится в папке проекта.".into());
        }
        command.arg(npm);
    }
    command.args(args).current_dir(root).env_clear();
    // Не наследовать секреты и опции загрузки модулей из окружения приложения.
    for key in [
        "SystemRoot",
        "SystemDrive",
        "ComSpec",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "PATHEXT",
        "PATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "USERNAME",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .env("NO_COLOR", "1")
        .env("CI", "1")
        .env("NPM_CONFIG_UPDATE_NOTIFIER", "false")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(Task::External(Box::new(command)))
}

struct Job(HANDLE);
impl Job {
    fn attach(child: &Child) -> Res<Self> {
        // SAFETY: job handle is owned until Drop, process remains alive for attachment.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(failure(std::io::Error::last_os_error()));
            }
            let job = Self(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
                || AssignProcessToJobObject(job.0, child.as_raw_handle()) == 0
            {
                return Err(failure(std::io::Error::last_os_error()));
            }
            Ok(job)
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn capture(mut pipe: impl Read + Send + 'static, sender: mpsc::SyncSender<String>) {
    std::thread::spawn(move || {
        let mut bytes = [0u8; 4096];
        let mut rest = Vec::new();
        while let Ok(n) = pipe.read(&mut bytes) {
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&bytes[..n]);
            let mut end = rest.len();
            if let Err(e) = std::str::from_utf8(&rest) {
                if e.error_len().is_none() {
                    end = e.valid_up_to();
                }
            }
            if end > 0
                && sender
                    .send(String::from_utf8_lossy(&rest[..end]).to_string())
                    .is_err()
            {
                return;
            }
            rest.drain(..end);
        }
        if !rest.is_empty() {
            let _ = sender.send(String::from_utf8_lossy(&rest).to_string());
        }
    });
}

fn check_json(root: &Path, cancel: &AtomicBool, output: impl Fn(&str)) -> Res<Value> {
    let tree = files::tree(root, "")?;
    let mut n = 0;
    let mut errors = 0;
    for row in tree["items"].as_array().into_iter().flatten() {
        let Some(path) = row["path"].as_str() else {
            continue;
        };
        if row["dir"] == true || !path.to_lowercase().ends_with(".json") {
            continue;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Проверка остановлена.".into());
        }
        n += 1;
        let result = files::read(root, path).and_then(|s| {
            let text = s.ok_or_else(|| "Файл отсутствует.".to_owned())?;
            serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).map_err(failure)
        });
        match result {
            Ok(_) => output(&format!("✓ {path}\n")),
            Err(e) => {
                errors += 1;
                output(&format!("× {path}  {e}\n"))
            }
        }
    }
    if n == 0 {
        return Err("В корне проекта нет доступных JSON-файлов.".into());
    }
    if tree["truncated"] == true {
        return Err("Слишком много объектов в корне. Проверена только часть.".into());
    }
    output(&format!("Проверено файлов — {n}, ошибок — {errors}.\n"));
    Ok(json!({"ok":errors==0,"code":if errors==0 {0} else {1}}))
}

fn execute(mut cmd: Command, cancel: &AtomicBool, output: impl Fn(&str)) -> Res<Value> {
    // Задача уже зарегистрирована. Смена режима до регистрации видна через
    // is_offline, а после регистрации также выставляет флаг отмены.
    #[cfg(not(test))]
    if crate::app::is_offline() {
        return Err("Запуск отменён при переходе в автономный режим.".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Запуск отменён.".into());
    }
    let mut child = cmd.spawn().map_err(failure)?;
    let job = match Job::attach(&child) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    let (sender, receiver) = mpsc::sync_channel(40);
    if let Some(out) = child.stdout.take() {
        capture(out, sender.clone())
    }
    if let Some(err) = child.stderr.take() {
        capture(err, sender.clone())
    }
    drop(sender);
    let start = Instant::now();
    let mut total = 0usize;
    let mut append = |text: String| {
        if total >= LOG_LIMIT {
            return;
        }
        total += text.len();
        output(&text);
        if total >= LOG_LIMIT {
            output("\nДостигнут предел вывода (256 КиБ).\n")
        }
    };
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failure)? {
            break status;
        }
        if cancel.load(Ordering::Acquire) || start.elapsed() > Duration::from_secs(300) {
            drop(job);
            let _ = child.wait();
            return Err(if cancel.load(Ordering::Acquire) {
                "Задача остановлена."
            } else {
                "Превышено время выполнения (5 минут). "
            }
            .into());
        }
        match receiver.recv_timeout(Duration::from_millis(40)) {
            Ok(text) => append(text),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    drop(job);
    while let Ok(text) = receiver.recv_timeout(Duration::from_millis(300)) {
        append(text)
    }
    Ok(json!({"ok":status.success(),"code":status.code()}))
}

pub(super) fn run(root: &Path, id: &str, task: Task, output: impl Fn(&str)) -> Res<Value> {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut guard = ACTIVE.lock().map_err(|_| BUSY)?;
        if guard.is_some() {
            return Err("Дождитесь завершения активной задачи.".into());
        }
        *guard = Some((root.to_owned(), id.to_owned(), cancel.clone()));
    }
    let result = match task {
        Task::Json => check_json(root, &cancel, output),
        Task::External(cmd) => execute(*cmd, &cancel, output),
    };
    *ACTIVE.lock().map_err(|_| BUSY)? = None;
    result
}
