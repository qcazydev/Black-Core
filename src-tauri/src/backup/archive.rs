//! Streaming, uncompressed archive. A group never contains absolute source or destination paths.
//! Magic | file bytes in manifest order | UTF-8 manifest | SHA256(manifest) | manifest length LE64.
use super::*;
use std::io::{self, SeekFrom};
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const MAGIC: &[u8; 8] = b"BCBKP001";
const LIMIT: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 250_000;
const CHUNK: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub version: u32,
    pub created: u64,
    pub data: Value,
    pub groups: Vec<Group>,
    pub omitted: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    pub id: String,
    pub name: String,
    pub files: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub path: String,
    pub size: u64,
    pub digest: [u8; 32],
}
impl Group {
    pub fn model(&self) -> bool {
        self.id.starts_with("m-")
    }
    pub fn summary(&self) -> Value {
        json!({"id":self.id,"name":self.name,"model":self.model(),"bytes":self.files.iter().map(|f| f.size).sum::<u64>(),"count":self.files.len()})
    }
}
struct Source {
    group: Group,
    root: PathBuf,
    omitted: u64,
}

fn valid_name(s: &str) -> bool {
    let s = s.to_lowercase();
    let stem = s.split('.').next().unwrap_or("").trim_end();
    !s.is_empty()
        && s.len() <= 255
        && !s.ends_with(['.', ' '])
        && !s.contains([':', '/', '\\', '?', '*', '"', '<', '>', '|'])
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && !matches!(stem, "con" | "conin$" | "conout$" | "prn" | "aux" | "nul")
        && !stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|s| {
                matches!(
                    s,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        && !matches!(
            s.as_str(),
            ".git"
                | ".hg"
                | ".svn"
                | ".aws"
                | ".ssh"
                | ".gnupg"
                | ".npmrc"
                | ".pypirc"
                | ".netrc"
                | ".kube"
                | ".azure"
                | ".cargo"
                | "target"
                | "node_modules"
                | ".venv"
                | ".codex"
                | ".agents"
                | "__pycache__"
                | "credentials"
                | "id_rsa"
                | "id_ed25519"
                | "id_dsa"
                | "id_ecdsa"
                | "desktop.ini"
        )
        && !s.starts_with(".env")
        && !s.contains("secret")
        && !s.contains("credentials")
        && !s.starts_with(".bc-")
        && ![
            ".key",
            ".pfx",
            ".pem",
            ".p12",
            ".kdbx",
            ".bcbackup",
            ".partial",
            ".sqlite3",
            ".sqlite3-wal",
            ".sqlite3-shm",
            ".lnk",
            ".url",
            ".scf",
            ".part",
        ]
        .iter()
        .any(|e| s.ends_with(e))
}
fn valid_path(path: &str, model: bool) -> bool {
    path.len() <= 4096
        && path.split('/').count() <= 64
        && path.split('/').all(valid_name)
        && (!model || !path.contains('/'))
        && path.to_lowercase().ends_with(".gguf") == model
}
fn checked_dir(path: &Path) -> Res<File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(err)?;
    let m = file.metadata().map_err(err)?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err("Папка не должна быть ссылкой или точкой перенаправления.".into());
    }
    Ok(file)
}
// Pin all directory components against replacement for the duration of a read/write.
fn pin(dir: &Path) -> Res<Vec<File>> {
    local_only(dir)?;
    let mut locks = Vec::new();
    for p in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if p.parent().is_some() {
            locks.push(checked_dir(p)?)
        }
    }
    Ok(locks)
}
fn regular(path: &Path) -> Res<File> {
    let _locks = pin(path.parent().ok_or(INVALID)?)?;
    let f = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(err)?;
    let m = f.metadata().map_err(err)?;
    // SAFETY: the live file handle and output buffer are valid for this call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) };
    if ok == 0
        || !m.is_file()
        || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nNumberOfLinks != 1
    {
        return Err("Ссылки, перенаправления и подменённые файлы запрещены.".into());
    }
    Ok(f)
}
fn enough_space(dir: &Path, amount: u64) -> Res<()> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: null-terminated path, writable free-space counter and two optional null pointers.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(err(io::Error::last_os_error()));
    }
    if free < amount {
        return Err("На выбранном диске недостаточно места.".into());
    }
    Ok(())
}

fn visit(source: &mut Source, base: &str) -> Res<()> {
    let folder = source.root.join(base);
    let _lock = checked_dir(&folder)?;
    for item in fs::read_dir(&folder).map_err(err)? {
        check()?;
        let item = item.map_err(err)?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        let relative = if base.is_empty() {
            name.to_string()
        } else {
            format!("{base}/{name}")
        };
        let m = fs::symlink_metadata(item.path()).map_err(err)?;
        if !valid_path(&relative, false)
            || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || name.contains('\u{fffd}')
        {
            source.omitted += 1;
        } else if m.is_dir() {
            visit(source, &relative)?;
        } else if m.is_file() {
            if source.group.files.len() >= MAX_FILES {
                return Err("Слишком много файлов в проекте.".into());
            }
            source.group.files.push(Entry {
                path: relative,
                size: m.len(),
                digest: [0; 32],
            });
        }
    }
    Ok(())
}
pub(super) fn model_id(path: &str) -> String {
    format!("m-{:x}", Sha256::digest(path.as_bytes()))
}
fn gguf_parts(name: &str) -> Res<Vec<String>> {
    if !valid_path(name, true) {
        return Err(INVALID.into());
    }
    let Some((base, count)) = name[..name.len() - 5].rsplit_once("-of-") else {
        return Ok(vec![name.to_owned()]);
    };
    let Some((stem, num)) = base.rsplit_once('-') else {
        return Ok(vec![name.to_owned()]);
    };
    if count.len() != 5
        || num.len() != 5
        || !num.bytes().chain(count.bytes()).all(|b| b.is_ascii_digit())
    {
        return Ok(vec![name.to_owned()]);
    }
    let count = count.parse::<usize>().map_err(err)?;
    if num != "00001" || !(1..=65535).contains(&count) {
        return Err("Проверьте первую часть GGUF.".into());
    }
    Ok((1..=count)
        .map(|i| format!("{stem}-{i:05}-of-{count:05}.gguf"))
        .collect())
}
fn source(id: String, name: &str, root: &Path, model: bool) -> Res<Source> {
    let mut result = Source {
        group: Group {
            id,
            name: name.to_string(),
            files: vec![],
        },
        root: root.to_owned(),
        omitted: 0,
    };
    if model {
        let dir = root.parent().ok_or(INVALID)?;
        let _locks = pin(dir)?;
        result.root = dir.to_owned();
        for path in gguf_parts(root.file_name().and_then(|v| v.to_str()).ok_or(INVALID)?)? {
            let m = fs::symlink_metadata(dir.join(&path)).map_err(err)?;
            if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(INVALID.into());
            }
            result.group.files.push(Entry {
                path,
                size: m.len(),
                digest: [0; 32],
            });
        }
    } else {
        let _locks = pin(root)?;
        visit(&mut result, "")?;
    }
    Ok(result)
}
fn sources(
    snapshot: &data::Snapshot,
    selected: Option<&BTreeSet<String>>,
) -> Res<(Vec<Source>, Vec<Value>)> {
    let mut sources = Vec::new();
    let mut issues = Vec::new();
    let mut total = 0usize;
    let mut add = |id: String, name: &str, path: &str, model: bool| -> Res<()> {
        if selected.is_some_and(|s| !s.contains(&id)) {
            return Ok(());
        }
        let result = if !model && !snapshot.roots.contains(path) {
            Err("Повторно выберите папку проекта.".into())
        } else {
            source(id.clone(), name, Path::new(path), model)
        };
        match result {
            Ok(source) => {
                total += source.group.files.len();
                if total > MAX_FILES {
                    return Err("Слишком много файлов для одной копии.".into());
                }
                sources.push(source);
            }
            Err(e) if selected.is_none() => {
                check()?;
                issues.push(json!({"id":id,"name":name,"model":model,"reason":e}));
            }
            Err(e) => return Err(e),
        }
        Ok(())
    };
    if let Some(projects) = snapshot.docs["project"].as_object() {
        for (id, p) in projects {
            add(
                format!("p-{id}"),
                p["name"].as_str().ok_or(INVALID)?,
                p["root"].as_str().ok_or(INVALID)?,
                false,
            )?;
        }
    }
    if let Some(models) = snapshot.docs["settings"]["main"]["local"].as_array() {
        for m in models {
            let path = m["path"].as_str().ok_or(INVALID)?;
            add(
                model_id(path),
                m["name"].as_str().ok_or(INVALID)?,
                path,
                true,
            )?;
        }
    }
    if selected.is_some_and(|set| sources.len() != set.len()) {
        return Err(STALE.into());
    }
    Ok((sources, issues))
}

pub(super) fn inventory(snapshot: &data::Snapshot) -> Res<Value> {
    let (sources, mut groups) = sources(snapshot, None)?;
    let omitted = sources.iter().map(|s| s.omitted).sum::<u64>();
    groups.extend(sources.iter().map(|s| s.group.summary()));
    Ok(json!({"groups":groups,"omitted":omitted}))
}

fn gguf(file: &mut File) -> Res<()> {
    let mut header = [0u8; 4];
    file.read_exact(&mut header).map_err(err)?;
    if &header != b"GGUF" {
        return Err("Заголовок GGUF отсутствует.".into());
    }
    file.rewind().map_err(err)
}
fn sensitive(file: &mut File, buf: &mut [u8]) -> Res<bool> {
    let mut tail = String::new();
    loop {
        check()?;
        let count = file.read(buf).map_err(err)?;
        if count == 0 {
            break;
        }
        tail.push_str(&String::from_utf8_lossy(&buf[..count]));
        if data::secret(&tail) {
            return Ok(true);
        }
        tail.drain(..tail.floor_char_boundary(tail.len().saturating_sub(512)));
    }
    file.rewind().map_err(err)?;
    Ok(false)
}

fn stream(
    reader: &mut File,
    dest: &mut impl Write,
    size: u64,
    buf: &mut [u8],
    progress: &mut Progress,
) -> Res<[u8; 32]> {
    let mut remaining = size;
    let mut sha = Sha256::new();
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[..n]).map_err(err)?;
        sha.update(&buf[..n]);
        dest.write_all(&buf[..n]).map_err(err)?;
        progress.tick(n as u64)?;
        remaining -= n as u64;
    }
    Ok(sha.finalize().into())
}

pub(super) fn create(
    path: &Path,
    snapshot: &data::Snapshot,
    options: &Selection,
    progress: &mut Progress,
) -> Res<Value> {
    let parent = path.parent().ok_or(INVALID)?;
    let _locks = pin(parent)?;
    if !path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("bcbackup"))
        || path.try_exists().map_err(err)?
    {
        return Err("Укажите новое имя файла .bcbackup. Существующие архивы сохраняются.".into());
    }
    let mut metadata = data::select(snapshot, options)?;
    data::validate(&metadata)?;
    let (sources, _) = sources(snapshot, Some(&options.groups))?;
    let mut omitted = sources.iter().map(|s| s.omitted).sum::<u64>();
    progress.total = sources
        .iter()
        .flat_map(|s| &s.group.files)
        .map(|e| e.size)
        .sum();
    let mut groups = Vec::new();
    let temp = parent.join(format!(".bc-{}.part", Uuid::new_v4()));
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&temp)
        .map_err(err)?;
    let write = || -> Res<()> {
        enough_space(parent, progress.total)?;
        out.write_all(MAGIC).map_err(err)?;
        let mut buf = vec![0; CHUNK];
        for source in sources {
            let mut group = source.group;
            let model = group.model();
            let mut members = vec![];
            for mut entry in group.files {
                check()?;
                let mut file = regular(&source.root.join(&entry.path))?;
                if file.metadata().map_err(err)?.len() != entry.size {
                    return Err(STALE.into());
                }
                if model {
                    gguf(&mut file)?
                } else if sensitive(&mut file, &mut buf)? {
                    omitted += 1;
                    progress.tick(entry.size)?;
                    continue;
                }
                entry.digest = stream(&mut file, &mut out, entry.size, &mut buf, progress)?;
                members.push(entry);
            }
            group.files = members;
            groups.push(group);
        }
        let manifest = Manifest {
            version: 1,
            created: now(),
            data: metadata.take(),
            groups,
            omitted,
        };
        let body = serde_json::to_vec(&manifest).map_err(err)?;
        if body.len() as u64 > LIMIT {
            return Err("Слишком много метаданных. Разделите копию на несколько архивов.".into());
        }
        out.write_all(&body)
            .and_then(|_| out.write_all(&Sha256::digest(&body)))
            .and_then(|_| out.write_all(&(body.len() as u64).to_le_bytes()))
            .map_err(err)?;
        out.sync_all().map_err(err)?;
        check()
    };
    let result = write();
    drop(out);
    // MoveFileW never replaces an existing destination, even if created after the picker.
    let result = result.and_then(|_| {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (from, to) = (wide(&temp), wide(path));
        // SAFETY: both UTF-16 paths are terminated and live through the call.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) }
            == 0
        {
            Err(err(io::Error::last_os_error()))
        } else {
            Ok(())
        }
    });
    if let Err(e) = result {
        let _ = fs::remove_file(temp);
        return Err(e);
    }
    Ok(json!({"path":path,"bytes":fs::metadata(path).map_err(err)?.len(),"omitted":omitted}))
}

pub(super) fn open(path: &Path) -> Res<(File, Manifest, [u8; 32])> {
    local_only(path)?;
    let mut file = regular(path)?;
    let size = file.metadata().map_err(err)?.len();
    let mut magic = [0; 8];
    file.read_exact(&mut magic).map_err(err)?;
    if size < 48 || &magic != MAGIC {
        return Err(INVALID.into());
    }
    file.seek(SeekFrom::End(-40)).map_err(err)?;
    let mut hash = [0; 32];
    file.read_exact(&mut hash).map_err(err)?;
    file.read_exact(&mut magic).map_err(err)?;
    let len = u64::from_le_bytes(magic);
    if len > LIMIT || len > size - 48 {
        return Err(INVALID.into());
    }
    let mut body = vec![0; len as usize];
    file.seek(SeekFrom::Start(size - 40 - len)).map_err(err)?;
    file.read_exact(&mut body).map_err(err)?;
    if Sha256::digest(&body).as_slice() != hash {
        return Err(INVALID.into());
    }
    let m: Manifest = serde_json::from_slice(&body).map_err(err)?;
    if m.version != 1 {
        return Err("Неподдерживаемая версия архива.".into());
    }
    data::validate(&m.data)?;
    let mut bytes = 0u64;
    let mut count = 0usize;
    let mut ids = BTreeSet::new();
    if m.groups.len() > MAX_FILES {
        return Err(INVALID.into());
    }
    for group in &m.groups {
        if !ids.insert(&group.id)
            || !data::valid_id(&group.id)
            || !(group.model() || group.id.starts_with("p-"))
            || group.name.len() > 4096
        {
            return Err(INVALID.into());
        }
        let mut paths = BTreeSet::new();
        if group.model() {
            let expected = gguf_parts(&group.files.first().ok_or(INVALID)?.path)?;
            if !group.files.iter().map(|e| &e.path).eq(expected.iter()) {
                return Err(INVALID.into());
            }
        }
        for e in &group.files {
            count += 1;
            if count > MAX_FILES
                || !valid_path(&e.path, group.model())
                || !paths.insert(e.path.to_lowercase())
            {
                return Err(INVALID.into());
            }
            bytes = bytes.checked_add(e.size).ok_or(INVALID)?;
        }
    }
    if bytes != size - 48 - len {
        return Err(INVALID.into());
    }
    file.seek(SeekFrom::Start(8)).map_err(err)?;
    Ok((file, m, hash))
}

#[derive(Default)]
pub(super) struct Output {
    pub root: Option<PathBuf>,
    pub folders: BTreeMap<String, PathBuf>,
    pub committed: bool,
    locks: Vec<File>,
}
impl Output {
    pub fn new(parent: Option<&Path>, options: &Selection, m: &Manifest) -> Res<Self> {
        let mut output = Self::default();
        if let Some(dir) = parent {
            output.locks = pin(dir)?;
            let bytes = m
                .groups
                .iter()
                .filter(|g| options.groups.contains(&g.id))
                .flat_map(|g| &g.files)
                .map(|e| e.size)
                .sum();
            enough_space(dir, bytes)?;
            let root = dir.join(format!("Black Core {}", Uuid::new_v4().simple()));
            fs::create_dir(&root).map_err(err)?;
            output.root = Some(root.clone());
            output.locks.push(checked_dir(&root)?);
        }
        Ok(output)
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if !self.committed {
            self.locks.clear();
            if let Some(root) = &self.root {
                let _ = fs::remove_dir_all(root);
            }
        }
    }
}

pub(super) fn transfer(
    file: &mut File,
    m: &Manifest,
    output: Option<(&mut Output, &Selection)>,
    progress: &mut Progress,
) -> Res<()> {
    let mut output = output;
    progress.total = m
        .groups
        .iter()
        .filter(|g| {
            output
                .as_ref()
                .is_none_or(|(_, opts)| opts.groups.contains(&g.id))
        })
        .flat_map(|g| &g.files)
        .map(|e| e.size)
        .sum();
    let mut buf = vec![0u8; CHUNK];
    for (index, group) in m.groups.iter().enumerate() {
        check()?;
        let mut folder = None;
        if let Some((dest, options)) = output.as_mut() {
            if !options.groups.contains(&group.id) {
                let bytes: u64 = group.files.iter().map(|e| e.size).sum();
                file.seek(SeekFrom::Current(i64::try_from(bytes).map_err(err)?))
                    .map_err(err)?;
                continue;
            }
            let name = if group.model() {
                "GGUF"
            } else {
                "Проект"
            };
            let dir = dest
                .root
                .as_ref()
                .ok_or(INVALID)?
                .join(format!("{name} {}", index + 1));
            fs::create_dir(&dir).map_err(err)?;
            dest.locks.push(checked_dir(&dir)?);
            dest.folders.insert(group.id.clone(), dir.clone());
            folder = Some(dir);
        }
        for entry in &group.files {
            check()?;
            if group.model() {
                if entry.size < 4 {
                    return Err(INVALID.into());
                }
                let pos = file.stream_position().map_err(err)?;
                let mut magic = [0; 4];
                file.read_exact(&mut magic).map_err(err)?;
                if &magic != b"GGUF" {
                    return Err(INVALID.into());
                }
                file.seek(SeekFrom::Start(pos)).map_err(err)?;
            }
            let actual = if let Some(dir) = &folder {
                let path = dir.join(&entry.path);
                let mut parent = dir.clone();
                let mut pins = Vec::new();
                for part in entry
                    .path
                    .split('/')
                    .take(entry.path.split('/').count() - 1)
                {
                    parent.push(part);
                    match fs::create_dir(&parent) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                        Err(e) => return Err(err(e)),
                    }
                    pins.push(checked_dir(&parent)?);
                }
                let mut out = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .share_mode(0)
                    .open(path)
                    .map_err(err)?;
                let digest = stream(file, &mut out, entry.size, &mut buf, progress)?;
                out.sync_all().map_err(err)?;
                digest
            } else {
                stream(file, &mut io::sink(), entry.size, &mut buf, progress)?
            };
            if actual != entry.digest {
                return Err(format!(
                    "Контрольная сумма файла {} не совпадает.",
                    entry.path
                ));
            }
        }
    }
    Ok(())
}
