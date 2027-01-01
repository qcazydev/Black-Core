//! Read-only Git view. The repository's config, hooks, attributes drivers and
//! user-level programs are not trusted. Run the fixed Git commands against a
//! private copy of HEAD and the index. Never refresh the original index.
use super::{context, failure, files, scratch::Scratch, terminal, Res};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    env,
    fs::{self, File},
    io::{self, Read},
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const LIMIT: usize = 256 * 1024;
const INVALID:&str="Не удалось безопасно прочитать метаданные Git. Поддерживаются обычные локальные репозитории с папкой .git.";

fn metadata_dir(path: &Path, handles: &mut Vec<File>) -> Res<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !files::is_link(&meta) => {
            handles.push(files::locked_directory(path)?);
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(INVALID.into()),
    }
}

fn hash(value: &str) -> Res<String> {
    let s = value.trim();
    if !matches!(s.len(), 40 | 64) || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(INVALID.into());
    }
    Ok(s.to_owned())
}

fn head(git: &Path) -> Res<(String, Option<String>)> {
    let raw = files::read_locked(&git.join("HEAD"))?.ok_or(INVALID)?;
    let Some(reference) = raw.trim().strip_prefix("ref: ") else {
        return Ok(("HEAD".into(), Some(hash(&raw)?)));
    };
    let branch = reference.strip_prefix("refs/heads/").ok_or(INVALID)?;
    if branch.contains('\\') || files::clean(reference).is_err() {
        return Err(INVALID.into());
    }
    let mut at = git.to_path_buf();
    let mut handles = Vec::new();
    let (parent, leaf) = reference.rsplit_once('/').ok_or(INVALID)?;
    let mut loose = true;
    for component in parent.split('/') {
        at.push(component);
        if !metadata_dir(&at, &mut handles)? {
            loose = false;
            break;
        }
    }
    if loose {
        if let Some(id) = files::read_locked(&at.join(leaf))? {
            return Ok((branch.into(), Some(hash(&id)?)));
        }
    }
    if let Some(refs) = files::read_locked(&git.join("packed-refs"))? {
        for line in refs.lines() {
            if let Some((id, name)) = line.split_once(' ') {
                if name == reference {
                    return Ok((branch.into(), Some(hash(id)?)));
                }
            }
        }
    }
    Ok((branch.into(), None))
}

fn native(path: &Path) -> Res<&str> {
    let path = path.to_str().ok_or(INVALID)?;
    Ok(path.strip_prefix(r"\\?\").unwrap_or(path))
}

pub(super) fn inspect(root: &Path) -> Res<Value> {
    let git = root.join(".git");
    let mut handles = vec![files::locked_directory(root)?];
    if !metadata_dir(&git, &mut handles)? {
        return Ok(json!({"repository":false,"status":"","diff":"","truncated":false}));
    }
    let objects = git.join("objects");
    if !metadata_dir(&objects, &mut handles)? {
        return Err(INVALID.into());
    }
    for path in ["info", "pack"] {
        metadata_dir(&objects.join(path), &mut handles)?;
    }
    // Never resolve an alternate object store or redirected object directory.
    for name in ["alternates", "http-alternates"] {
        match fs::symlink_metadata(objects.join("info").join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(INVALID.into()),
        }
    }
    for entry in fs::read_dir(&objects).map_err(failure)? {
        let path = entry.map_err(failure)?.path();
        if files::is_link(&fs::symlink_metadata(path).map_err(failure)?) {
            return Err(INVALID.into());
        }
    }

    let (branch, oid) = head(&git)?;
    let tmp = Scratch::new(root)?;
    fs::create_dir(tmp.path.join("refs")).map_err(failure)?;
    fs::create_dir(tmp.path.join("objects")).map_err(failure)?;
    let reference = oid.as_deref().unwrap_or("ref: refs/heads/unborn");
    fs::write(tmp.path.join("HEAD"), format!("{reference}\n")).map_err(failure)?;
    if oid.as_ref().is_some_and(|s| s.len() == 64) {
        fs::write(
            tmp.path.join("config"),
            "[core]\nrepositoryFormatVersion = 1\n[extensions]\nobjectFormat = sha256\n",
        )
        .map_err(failure)?;
    }
    if let Some(index) = files::regular_file(&git.join("index"))? {
        let mut dest = File::create_new(tmp.path.join("index")).map_err(failure)?;
        const MAX_INDEX: u64 = 64 * 1024 * 1024;
        if io::copy(&mut index.take(MAX_INDEX + 1), &mut dest).map_err(failure)? > MAX_INDEX {
            return Err("Индекс Git превышает 64 МиБ.".into());
        }
    }

    let binary = terminal::executable(root, "git.exe")?;
    let end = Instant::now() + Duration::from_secs(20);
    let mut truncated = false;
    let mut run = |args: &[&str]| -> Res<String> {
        let mut cmd = Command::new(&binary);
        cmd.env_clear();
        for key in ["SystemRoot", "SystemDrive", "TEMP", "TMP"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_DIR", native(&tmp.path)?)
            .env("GIT_WORK_TREE", native(root)?)
            .env("GIT_OBJECT_DIRECTORY", native(&objects)?)
            .args([
                "--no-optional-locks",
                "--no-pager",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=NUL",
                "-c",
                "core.quotepath=false",
                "-c",
                "color.ui=false",
                "-c",
                "protocol.allow=never",
            ])
            .args(args)
            .current_dir(root)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = RefCell::new(String::new());
        let result = terminal::execute(cmd, &AtomicBool::new(false), end, true, |s| {
            output.borrow_mut().push_str(s)
        })?;
        let text = output.into_inner();
        if result["ok"] != true {
            return Err(INVALID.into());
        }
        truncated |= text.len() >= LIMIT;
        Ok(text)
    };
    let status = run(&[
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
        "--no-renames",
        "--ignore-submodules=all",
    ])?;
    let mut diff = String::new();
    if !status.trim().is_empty() {
        for (cached, title) in [(true, "В индексе"), (false, "Рабочая копия")] {
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-renames",
                "--ignore-submodules=all",
            ];
            if cached {
                args.push("--cached");
            }
            args.push("--");
            let part = run(&args)?;
            if !part.trim().is_empty() {
                diff.push_str(title);
                diff.push('\n');
                for line in part.lines() {
                    if context::is_sensitive(line) {
                        diff.push_str("[Скрыто возможное конфиденциальное значение]");
                    } else {
                        diff.push_str(line);
                    }
                    diff.push('\n');
                }
            }
        }
    }
    if diff.len() > LIMIT {
        diff.truncate(diff.floor_char_boundary(LIMIT));
        truncated = true;
    }
    Ok(json!({"repository":true,"branch":branch,"status":status,"diff":diff,"truncated":truncated}))
}
