use super::*;
use std::io::SeekFrom;

fn shard_bytes(no: u16, count: u16, tensors: u64, total: u32) -> Vec<u8> {
    let mut bytes = b"GGUF".to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend(tensors.to_le_bytes());
    bytes.extend(if no == 0 { 4u64 } else { 3u64 }.to_le_bytes());
    let mut field = |key: &str, kind: u32, value: &[u8]| {
        bytes.extend((key.len() as u64).to_le_bytes());
        bytes.extend(key.as_bytes());
        bytes.extend(kind.to_le_bytes());
        if kind == 8 {
            bytes.extend((value.len() as u64).to_le_bytes());
        }
        bytes.extend_from_slice(value);
    };
    if no == 0 {
        field("general.architecture", 8, b"test");
    }
    field("split.no", 2, &no.to_le_bytes());
    field("split.count", 2, &count.to_le_bytes());
    field("split.tensors.count", 5, &total.to_le_bytes());
    bytes.extend([0; 256]);
    bytes
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("backup-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn save(store: &Store, kind: &str, id: &str, value: Value) {
    store
        .call("db.save", &json!({"kind":kind,"id":id,"value":value}))
        .unwrap();
}
fn chat(title: &str) -> Value {
    json!({"id":"c","title":title,"at":5,"project":"a","draft":"не отправлено",
        "summary":{"through":"q","text":"цель"},
        "messages":[{"role":"user","id":"q","at":1,"content":"Для теста sk-abcdefg12345678"},
        {"role":"assistant","id":"r","at":2,"content":"Ответ",
         "projectContext":{"paths":1,"files":[{"path":"src/main.rs","partial":false}],"truncated":false},
         "agent":{"stage":"План","events":[],"step":1,"tokens":1,"files":[],"checks":[]}}]})
}
fn preview(store: &Store, path: &Path) -> Preview {
    let (mut file, m, hash) = archive::open(path).unwrap();
    archive::transfer(&mut file, &m, None, &mut Progress::default()).unwrap();
    let s = data::snapshot(store).unwrap();
    Preview {
        token: "test".into(),
        path: path.to_owned(),
        hash,
        current: s.digest,
        bindable: data::unbound(&m, &s),
        bindings: BTreeMap::new(),
    }
}
fn apply(store: &Store, p: &Preview, opts: &Selection, parent: Option<&Path>) -> Res<Value> {
    let (mut file, m, hash) = archive::open(&p.path)?;
    if hash != p.hash {
        return Err(STALE.into());
    }
    restore(
        store,
        p,
        opts,
        &mut file,
        &m,
        parent,
        &mut Progress::default(),
    )
}
#[test]
fn roundtrip_and_conflicts() {
    let t = Temp::new();
    let source = Store::open(&t.0.join("original.sqlite")).unwrap();
    let folder = t.0.join("external");
    fs::create_dir_all(folder.join("src")).unwrap();
    fs::write(folder.join("src/main.rs"), "fn main(){}").unwrap();
    fs::write(folder.join(".env"), "HIDDEN_FILE").unwrap();
    fs::write(
        folder.join("config.json"),
        r#"{"API_KEY":"NO_EXPORT_THIS"}"#,
    )
    .unwrap();
    fs::write(folder.join("extra.gguf"), "UNSELECTED_MODEL").unwrap();
    let m = t.0.join("model-00001-of-00002.gguf");
    fs::write(&m, shard_bytes(0, 2, 3, 4)).unwrap();
    fs::write(
        t.0.join("model-00002-of-00002.gguf"),
        shard_bytes(1, 2, 1, 4),
    )
    .unwrap();
    let id = m.to_str().unwrap();
    source.root(folder.to_str().unwrap()).unwrap();
    save(&source, "chat", "c", chat("сохранённый чат"));
    save(
        &source,
        "project",
        "a",
        json!({"id":"a","name":"Demo","root":folder,"instructions":"Идея",
    "memory":{"constraints":"офлайн"},"skills":["skill"]}),
    );
    save(
        &source,
        "settings",
        "skills",
        json!({"items":[{"id":"skill","name":"Обзор","description":"Описание","instructions":"Текст","requiresTools":false}]}),
    );
    save(
        &source,
        "settings",
        "main",
        json!({"provider":"builtin","autoLoad":true,"local":[{"name":"Split","path":m}],"profiles":{id:{"context":100000,"backend":"mixed"}},"size":15,
 "configs":{"builtin":{"provider":"builtin","baseUrl":"","model":"test","context":8192,"maxTokens":4096,
 "apiKey":"NO_EXPORT_THIS","cloudConfirmed":true}}}),
    );
    let snap = data::snapshot(&source).unwrap();
    let groups = archive::inventory(&snap).unwrap();
    assert_eq!(groups["groups"].as_array().unwrap().len(), 2);
    let model = archive::model_id(id);
    let opts = Selection::parse(json!({"sections":SECTIONS,"groups":["p-a",model]})).unwrap();
    let path = t.0.join("test.bcbackup");
    let info = archive::create(&path, &snap, &opts, &mut Progress::default()).unwrap();
    assert!(info["omitted"].as_u64().unwrap() >= 3);
    assert!(archive::create(&path, &snap, &opts, &mut Progress::default()).is_err());
    let bytes = fs::read(&path).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    for bad in [
        "HIDDEN_FILE",
        "NO_EXPORT_THIS",
        "UNSELECTED_MODEL",
        "sk-abcdefg12345678",
        "cloudConfirmed",
        "autoLoad",
        "external",
    ] {
        assert!(!text.contains(bad), "{bad}");
    }
    let target_path = t.0.join("target.sqlite");
    let target = Store::open(&target_path).unwrap();
    save(&target, "chat", "c", chat("свежий чат"));
    save(
        &target,
        "settings",
        "main",
        json!({"autoLoad":true,"active":"old.gguf"}),
    );
    let p = preview(&target, &path);
    assert!(p.bindable.contains("a"));
    let result = apply(&target, &p, &opts, Some(&t.0)).unwrap();
    assert_eq!(result["skipped"], 1);
    let docs = data::snapshot(&target).unwrap().docs;
    assert_eq!(docs["chat"]["c"]["title"], "свежий чат");
    let current = &docs["project"]["a"];
    assert_eq!(current["memory"]["constraints"], "офлайн");
    let new_root = Path::new(current["root"].as_str().unwrap());
    assert_ne!(new_root, folder);
    assert_eq!(
        fs::read_to_string(new_root.join("src/main.rs")).unwrap(),
        "fn main(){}"
    );
    assert!(!new_root.join("config.json").exists());
    let prefs = &docs["settings"]["main"];
    assert_eq!(prefs["autoLoad"], true);
    let file = prefs["local"][0]["path"].as_str().unwrap();
    assert_ne!(file, id);
    assert_eq!(prefs["profiles"][file]["context"], 100000);
    assert_eq!(
        fs::read(Path::new(file).with_file_name("model-00002-of-00002.gguf")).unwrap(),
        shard_bytes(1, 2, 1, 4)
    );
    assert_eq!(docs["settings"]["skills"]["items"][0]["name"], "Обзор");
    assert!(target.offline());
    assert_eq!(target.roots().unwrap(), [new_root.to_str().unwrap()]);
    let replace = Selection::parse(json!({"sections":["chats"],"replace":true})).unwrap();
    assert_eq!(apply(&target, &p, &replace, None).unwrap_err(), STALE);
    let p = preview(&target, &path);
    apply(&target, &p, &replace, None).unwrap();
    drop(target);
    let target = Store::open(&target_path).unwrap();
    let docs = data::snapshot(&target).unwrap().docs;
    assert_eq!(docs["chat"]["c"]["title"], "сохранённый чат");
    assert_eq!(docs["chat"]["c"]["draft"], "не отправлено");
    assert_eq!(docs["chat"]["c"]["summary"]["text"], "цель");
    crate::workspace::revoke(new_root.to_str().unwrap());
}

#[test]
fn no_grants_from_metadata_and_no_unrequested_files() {
    let t = Temp::new();
    let db = Store::open(&t.0.join("source")).unwrap();
    save(
        &db,
        "project",
        "p",
        json!({"id":"p","name":"Test","instructions":"","root":t.0}),
    );
    let opts = Selection::parse(json!({"sections":["projects"]})).unwrap();
    let path = t.0.join("data.bcbackup");
    archive::create(
        &path,
        &data::snapshot(&db).unwrap(),
        &opts,
        &mut Progress::default(),
    )
    .unwrap();
    let target = Store::open(&t.0.join("target")).unwrap();
    let p = preview(&target, &path);
    assert_eq!(apply(&target, &p, &opts, None).unwrap()["skipped"], 1);
    assert!(target.roots().unwrap().is_empty());
    assert!(data::snapshot(&target).unwrap().docs["project"]["p"].is_null());
    assert!(data::validate(
        &json!({"projects":{"p":{"id":"p","name":"test","instructions":"","root":"C:\\Private"}}})
    )
    .is_err());
    assert!(data::validate(&json!({"settings":{"autoLoad":true}})).is_err());
    assert!(data::validate(&json!({"chats":{"c":{"id":"c","messages":"invalid"}}})).is_err());
}
#[test]
fn excludes_credentials_in_endpoint_and_remote_profile_id() {
    let t = Temp::new();
    let db = Store::open(&t.0.join("db")).unwrap();
    let endpoint = "https://example.test/v1?auth=NO_EXPORT_THIS";
    let id = json!(["compatible", endpoint, "llm"]).to_string();
    let config = json!({"provider":"compatible","baseUrl":endpoint,"model":"llm",
        "context":4096,"maxTokens":256,"customAuth":"NO_EXPORT_THIS"});
    save(
        &db,
        "settings",
        "main",
        json!({"configs":{"compatible":config},"generations":{id.clone():config},"presets":{id:{"active":"default"}}}),
    );
    let opts = Selection::parse(json!({"sections":["profiles","settings"]})).unwrap();
    let data = data::select(&data::snapshot(&db).unwrap(), &opts).unwrap();
    assert!(!data.to_string().contains("NO_EXPORT_THIS"));
    assert_eq!(data["settings"]["configs"]["compatible"]["baseUrl"], "");
    data::validate(&data).unwrap();
}
#[test]
fn corrupt_copy_cannot_replace_db_or_external_files() {
    let t = Temp::new();
    let db = Store::open(&t.0.join("source")).unwrap();
    let dir = t.0.join("src");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("test.txt"), "keep").unwrap();
    db.root(dir.to_str().unwrap()).unwrap();
    save(
        &db,
        "project",
        "p",
        json!({"id":"p","name":"Test","instructions":"","root":dir}),
    );
    save(&db, "chat", "c", chat("old"));
    let opts =
        Selection::parse(json!({"sections":["chats"],"groups":["p-p"],"replace":true})).unwrap();
    let path = t.0.join("data.bcbackup");
    archive::create(
        &path,
        &data::snapshot(&db).unwrap(),
        &opts,
        &mut Progress::default(),
    )
    .unwrap();
    save(&db, "chat", "c", chat("new"));
    let p = preview(&db, &path);
    let mut f = fs::OpenOptions::new().write(true).open(&path).unwrap();
    f.seek(SeekFrom::Start(8)).unwrap();
    f.write_all(b"oops").unwrap();
    drop(f);
    let parent = t.0.join("outputs");
    fs::create_dir(&parent).unwrap();
    assert!(apply(&db, &p, &opts, Some(&parent)).is_err());
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(dir.join("test.txt")).unwrap(), "keep");
    assert_eq!(
        data::snapshot(&db).unwrap().docs["chat"]["c"]["title"],
        "new"
    );
    let mut bytes = fs::read(&path).unwrap();
    let n = bytes.len();
    bytes[n - 41] ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(archive::open(&path).is_err());
}
#[test]
fn invalid_archive_names_and_overflows() {
    let t = Temp::new();
    let path = t.0.join("bad.bcbackup");
    for (name, size) in [
        ("../escape", 0),
        ("ok/../../escape", 0),
        ("C:/tmp", 0),
        ("folder\\bad", 0),
        ("file:stream", 0),
        ("NUL.txt", 0),
        ("safe.bin", u64::MAX),
    ] {
        let m = json!({"version":1,"created":1,"data":{},"omitted":0,"groups":[{"id":"p-1","name":"bad","files":[{"path":name,"size":size,"digest":vec![0;32]}]}]});
        let body = serde_json::to_vec(&m).unwrap();
        let mut f = File::create(&path).unwrap();
        f.write_all(b"BCBKP001").unwrap();
        f.write_all(&body).unwrap();
        f.write_all(&Sha256::digest(&body)).unwrap();
        f.write_all(&(body.len() as u64).to_le_bytes()).unwrap();
        drop(f);
        assert!(archive::open(&path).is_err(), "{name}");
    }
}
#[test]
#[ignore = "Uses a local test GGUF selected via BLACK_CORE_BACKUP_TEST_GGUF"]
fn real_model_round_trip() {
    let t = Temp::new();
    let db = Store::open(&t.0.join("test.sqlite")).unwrap();
    let model = PathBuf::from(std::env::var("BLACK_CORE_BACKUP_TEST_GGUF").unwrap());
    save(
        &db,
        "settings",
        "main",
        json!({"local":[{"path":model,"name":"Smoke"}]}),
    );
    let opts =
        Selection::parse(json!({"groups":[archive::model_id(model.to_str().unwrap())]})).unwrap();
    let path = t.0.join("model.bcbackup");
    archive::create(
        &path,
        &data::snapshot(&db).unwrap(),
        &opts,
        &mut Progress::default(),
    )
    .unwrap();
    let p = preview(&db, &path);
    let result = apply(&db, &p, &opts, Some(&t.0)).unwrap();
    let saved = Path::new(result["folder"].as_str().unwrap())
        .join("GGUF 1")
        .join(model.file_name().unwrap());
    let digest = |p: &Path| {
        let mut f = File::open(p).unwrap();
        let mut hash = Sha256::new();
        std::io::copy(&mut f, &mut hash).unwrap();
        hash.finalize()
    };
    assert_eq!(digest(&saved), digest(&model));
    eprintln!("Verified {} bytes of GGUF", saved.metadata().unwrap().len());
}
