//! Ephemeral copies for opt-in project checks. They separate routine test and
//! build output from the checkout. The process still has the user's Windows rights.
use super::{
    context::{self, Policy},
    failure, files, Res,
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

pub(super) struct Scratch {
    pub(super) path: PathBuf,
    parent: PathBuf,
}

impl Scratch {
    pub(super) fn new(root: &Path) -> Res<Self> {
        let base = std::env::temp_dir();
        let parent =
            files::canonical_root(base.to_str().ok_or("Недоступен путь временной папки.")?)?;
        if parent.starts_with(root) {
            return Err(
                "Выберите отдельную папку проекта, не содержащую временные файлы Windows.".into(),
            );
        }
        let path = parent.join(format!("black-core-check-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(failure)?;
        Ok(Self { path, parent })
    }

    pub(super) fn copy_project(
        &self,
        root: &Path,
        input: &Value,
        cancel: &AtomicBool,
        end: Instant,
    ) -> Res<()> {
        let mut policy = Policy::new(input)?;
        let mut todo = vec![String::new()];
        let mut remaining = 12000;
        let mut bytes = 0;
        let mut count = 0;
        while let Some(dir) = todo.pop() {
            let (items, cut) = files::scan(root, &dir, &mut remaining, true)?;
            if cut {
                return Err(
                    "Папка слишком велика для временной копии. Уточните исключения.".into(),
                );
            }
            for (path, is_dir, size, _) in items {
                if cancel.load(Ordering::Acquire) || Instant::now() >= end {
                    return Err("Создание копии остановлено или вышло время.".into());
                }
                if !policy.allows(root, &path, is_dir)? {
                    continue;
                }
                if is_dir {
                    todo.push(path);
                    continue;
                }
                if size > 1_048_576 {
                    return Err(format!(
                        "Файл {path} превышает 1 МиБ. Добавьте его в исключения."
                    ));
                }
                let text = files::read(root, &path)?
                    .ok_or("Проект изменился во время подготовки проверки.")?;
                if context::is_sensitive(&text) {
                    continue;
                }
                bytes += text.len();
                count += 1;
                if count > 2048 || bytes > 32 * 1024 * 1024 {
                    return Err(
                        "Временная копия ограничена 2048 файлами и 32 МиБ. Уточните исключения."
                            .into(),
                    );
                }
                files::replace(&self.path, &path, None, Some(&text))?;
            }
        }
        if count == 0 {
            return Err("Нет разрешённых исходников для тестовой копии.".into());
        }
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.path.parent() == Some(self.parent.as_path())
            && self
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.starts_with("black-core-check-"))
            && fs::canonicalize(&self.path).is_ok_and(|actual| actual == self.path)
            && fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_dir() && !files::is_link(&m))
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
