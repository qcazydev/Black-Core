use super::*;
use std::{cell::RefCell, fs};

static TEST_RUN: Mutex<()> = Mutex::new(());

struct TestProject {
    fixture: PathBuf,
    root: PathBuf,
}

impl TestProject {
    fn new() -> Self {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&parent).unwrap();
        let fixture = parent.join(format!("project-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&fixture).unwrap();
        let root = fixture.join("Тест с пробелами");
        fs::create_dir(&root).unwrap();
        authorize(root.to_str().unwrap()).unwrap();
        let root = authorized(root.to_str().unwrap()).unwrap();
        Self { fixture, root }
    }

    fn rpc(&self, op: &str, data: Value) -> Res<Value> {
        dispatch(
            &self.root,
            &self.fixture.join("journal.sqlite"),
            op,
            &data,
            true,
            |_| {},
        )
    }
}

impl Drop for TestProject {
    fn drop(&mut self) {
        if self.fixture.parent()
            == Some(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .as_path(),
            )
            && self
                .fixture
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("project-test-")
        {
            let _ = fs::remove_dir_all(&self.fixture);
        }
    }
}

#[test]
fn paths_must_stay_inside_authorized_root() {
    let p = TestProject::new();
    assert!(authorized(p.fixture.to_str().unwrap()).is_err());
    for bad in [
        "..",
        "../outside",
        "dir\\..\\x",
        "./a",
        "/outside",
        "C:\\x",
        "\\\\host\\share",
        "a.txt:secret",
        "a. ",
        "nul.TXT",
        "Com1.exe",
        "LPT¹",
        "a//b",
        ".git/config",
        ".env",
        "CONFIG~1",
        "secret.pem",
        "a/../b",
        "x\u{202e}txt",
    ] {
        assert!(p.rpc("ws.read", json!({"path":bad})).is_err(), "{bad}");
    }
    assert!(files::clean("src/components/Модуль.tsx").is_ok());
    let secret = p.fixture.join("outside.txt");
    fs::write(&secret, "недоступно").unwrap();
    fs::hard_link(&secret, p.root.join("linked.txt")).unwrap();
    assert!(files::read(&p.root, "linked.txt").is_err());
    assert!(files::replace(&p.root, "linked.txt", Some("недоступно"), None).is_err());
    assert_eq!(fs::read_to_string(&secret).unwrap(), "недоступно");
}

#[test]
fn context_finds_sources_and_refreshes_them() {
    let p = TestProject::new();
    fs::create_dir(p.root.join("src")).unwrap();
    fs::write(p.root.join("main.py"), "start()").unwrap();
    fs::write(p.root.join("README.md"), "# Test").unwrap();
    fs::write(p.root.join("aa.py"), "print(0)").unwrap();
    let module = p.root.join("src/payments.py");
    fs::write(&module, "def issue_refund(): return 42").unwrap();
    let context = |query: &str| {
        p.rpc("ws.context", json!({"query":query,"budget":4096}))
            .unwrap()
    };
    let data = context("Проверь ошибки проекта");
    assert_eq!(data["files"][0]["path"], "main.py");
    assert_eq!(data["files"][1]["path"], "README.md");
    assert_eq!(data["truncated"], false);
    let paths = data["paths"].as_array().unwrap();
    assert!(paths.contains(&json!("src/")) && paths.contains(&json!("src/payments.py")));
    assert!(!data.to_string().contains("project-test-"));
    let by_symbol = context("Где вызывается issue_refund?");
    assert_eq!(by_symbol["files"][0]["path"], "src/payments.py");
    fs::write(module, "return 43").unwrap();
    let by_path = context("Покажи SRC\\PAYMENTS.PY");
    assert_eq!(by_path["files"][0]["text"], "return 43");
    let reduced = p
        .rpc(
            "ws.context",
            json!({"query":"payments.py", "exclude":["SRC\\Payments.py","main.py"],"budget":4096}),
        )
        .unwrap();
    assert_eq!(reduced["files"].as_array().unwrap().len(), 2);
    assert!(!reduced.to_string().contains("return 43"));
}

#[test]
fn context_skips_private_and_unreadable_files() {
    let p = TestProject::new();
    for (path, text) in [
        (".env.local", "data"),
        ("config.json", "data"),
        ("backup.pem", "data"),
        ("credentials.py", "data"),
        ("bot.py", "BOT_TOKEN='data'"),
        ("api.ts", "const API_KEY = 'data'"),
        ("broken.py", "code\0data"),
        ("notes.md", "-----BEGIN OPENSSH PRIVATE KEY-----\ndata"),
        ("video.mp4", "data"),
    ] {
        fs::write(p.root.join(path), text).unwrap();
    }
    for name in [".git", "build", "node_modules", ".venv", "target"] {
        let dir = p.root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("lib.rs"), "data").unwrap();
    }
    let secret = p.fixture.join("outside.txt");
    fs::write(&secret, "data").unwrap();
    fs::hard_link(&secret, p.root.join("linked.txt")).unwrap();
    fs::write(p.root.join("main.py"), "hello").unwrap();
    let data = p
        .rpc(
            "ws.context",
            json!({"query":"../outside.txt linked.txt api.ts", "budget":65536}),
        )
        .unwrap();
    assert_eq!(data["paths"], json!(["main.py"]));
    assert_eq!(
        data["files"],
        json!([{"path":"main.py","text":"hello","partial":false,"startLine":1,"endLine":1}])
    );
    assert_eq!(data["truncated"], true);
}

#[test]
fn context_respects_json_byte_and_file_limits() {
    let p = TestProject::new();
    let prefix = "Первая строка — \"⚙️\"\r\n".repeat(3500);
    fs::write(
        p.root.join("module.py"),
        format!("{prefix}def special_target():\n    return 'ok'"),
    )
    .unwrap();
    for index in 0..15 {
        fs::write(
            p.root.join(format!("extra{index}.ts")),
            "export const A = 123;",
        )
        .unwrap();
    }
    for budget in [100, 256, 511, 1024, 2048, 4096, 48_000, 99_999] {
        let data = p
            .rpc(
                "ws.context",
                json!({"query":"special_target","budget":budget}),
            )
            .unwrap();
        assert!(data.to_string().len() <= budget.min(48_000));
        assert_eq!(data["truncated"], true);
        assert!(data["files"].as_array().unwrap().len() <= 6);
        if budget < 256 {
            assert_eq!(data["files"], json!([]));
        } else {
            assert_eq!(data["files"][0]["path"], "module.py");
            assert_eq!(data["files"][0]["partial"], true);
            assert!(data["files"][0]["text"]
                .as_str()
                .unwrap()
                .contains("special_target"));
        }
    }
    let data = p
        .rpc(
            "ws.context",
            json!({"query":"module.py","exclude":["module.py"],"budget":4096}),
        )
        .unwrap();
    assert_eq!(data["files"].as_array().unwrap().len(), 6);
}

#[test]
fn edit_compare_restart_undo_and_concurrent_save() {
    let p = TestProject::new();
    let path = "src/demo.js";
    let add = json!({"path":path,"original":null,"updated":"old","confirmed":true});
    let preview = p.rpc("ws.read", json!({"path":path})).unwrap();
    assert_eq!(preview["original"], Value::Null);
    let mut unconfirmed = add.clone();
    unconfirmed["confirmed"] = json!(false);
    assert!(p.rpc("ws.apply", unconfirmed).is_err());
    assert!(!p.root.join("src").exists());
    let created = p.rpc("ws.apply", add.clone()).unwrap();
    assert!(p.root.join("src").is_dir());
    assert!(p.rpc("ws.apply", add).is_err());
    let read = p.rpc("ws.read", json!({"path":path})).unwrap();
    assert_eq!(read["original"], "old");
    let edit = json!({"path":path,"original":read["original"],"updated":"new\n","confirmed":true});
    let changed = p.rpc("ws.apply", edit.clone()).unwrap();
    assert!(p.rpc("ws.apply", edit).is_err());
    assert_eq!(
        p.rpc("ws.history", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let diff = p.rpc("ws.inspect", changed.clone()).unwrap();
    assert_eq!(diff["original"], "new\n");
    assert_eq!(diff["updated"], "old");
    fs::write(p.root.join(path), "external").unwrap();
    let undo = json!({"id":changed["id"], "confirmed":true});
    assert!(p.rpc("ws.undo", undo.clone()).is_err());
    assert_eq!(fs::read_to_string(p.root.join(path)).unwrap(), "external");
    fs::write(p.root.join(path), "new\n").unwrap();
    p.rpc("ws.undo", undo.clone()).unwrap();
    assert!(p.rpc("ws.undo", undo).is_err());
    assert_eq!(fs::read_to_string(p.root.join(path)).unwrap(), "old");
    let undo_new = json!({"id":created["id"],"confirmed":true});
    assert!(p.rpc("ws.undo", undo_new).is_err());
    p.rpc(
        "ws.undo",
        json!({"id":created["id"],"confirmed":true,"deleteConfirmed":true}),
    )
    .unwrap();
    assert!(!p.root.join(path).exists());
}

#[test]
fn tree_search_delete_confirm_and_restore() {
    let p = TestProject::new();
    fs::write(p.root.join("doc.md"), "a\r\nСлово\r\n").unwrap();
    fs::write(p.root.join(".env.local"), "SECRET").unwrap();
    let tree = p.rpc("ws.tree", json!({})).unwrap();
    assert_eq!(tree["items"].as_array().unwrap().len(), 1);
    let search = p.rpc("ws.search", json!({"query":"словО"})).unwrap();
    assert_eq!(search["items"][0]["line"], 2);
    let mut delete =
        json!({"path":"doc.md","original":"a\r\nСлово\r\n","updated":null,"confirmed":true});
    assert!(p.rpc("ws.apply", delete.clone()).is_err());
    delete["deleteConfirmed"] = json!(true);
    let action = p.rpc("ws.apply", delete).unwrap();
    assert!(!p.root.join("doc.md").exists());
    p.rpc("ws.undo", json!({"id":action["id"],"confirmed":true}))
        .unwrap();
    assert_eq!(
        fs::read_to_string(p.root.join("doc.md")).unwrap(),
        "a\r\nСлово\r\n"
    );
}

#[test]
fn approved_test_runs_only_after_review() {
    let _serial = TEST_RUN.lock().unwrap_or_else(|e| e.into_inner());
    let p = TestProject::new();
    let path = "calc.test.cjs";
    let before = "require('node:assert').equal(2+2, 5);\n";
    let after = "require('node:assert').equal(2+2, 4);\n";
    fs::write(p.root.join(path), before).unwrap();
    let log = RefCell::new(String::new());
    let run = |cmd: &str, confirmed: bool, offline: bool| {
        dispatch(
            &p.root,
            &p.fixture.join("journal.sqlite"),
            "ws.run",
            &json!({"id":"test", "command":cmd,"confirmed":confirmed}),
            offline,
            |text| log.borrow_mut().push_str(text),
        )
    };
    assert!(run("node --test", false, false).is_err());
    assert!(run("node --test", true, true).is_err());
    assert!(run("node --test && exit", true, false).is_err());
    fs::write(p.root.join("package.json"), "{}").unwrap();
    assert_eq!(run("check-json", true, true).unwrap()["ok"], true);
    assert_eq!(run("node --test", true, false).unwrap()["ok"], false);
    let change = p
        .rpc(
            "ws.apply",
            json!({"path":path,"original":before,"updated":after,"confirmed":true}),
        )
        .unwrap();
    assert_eq!(
        run("node --test", true, false).unwrap()["ok"],
        true,
        "{}",
        log.borrow()
    );
    p.rpc("ws.undo", json!({"id":change["id"], "confirmed":true}))
        .unwrap();
    assert_eq!(fs::read_to_string(p.root.join(path)).unwrap(), before);
    println!("{}", log.borrow());
}

#[test]
fn agent_index_excludes_rules_and_finds_declarations() {
    let p = TestProject::new();
    for dir in ["src", "private", "src/tmp"] {
        fs::create_dir(p.root.join(dir)).unwrap();
    }
    for (name, text) in [
        (".gitignore", "private/\n*.temp.ts\n!saved.temp.ts\n"),
        ("src/.gitignore", "/hidden.ts\ntmp/\n"),
        (
            "src/fn.ts",
            "// hit\nexport function calculateRate() {\n  return 42;\n}\n",
        ),
        ("src/hidden.ts", "denied"),
        ("src/summary.ts", "Notes about calculateRate"),
        ("src/unsafe.ts", "const api_key = 'private'"),
        ("src/tmp/hello.rs", "ignored"),
        ("private/notes.md", "hidden"),
        ("app.temp.ts", "unsafe"),
        ("saved.temp.ts", "ok"),
    ] {
        fs::write(p.root.join(name), text).unwrap();
    }
    let tree = p
        .rpc("ws.agentTree", json!({"ignore":["src/summary.ts"]}))
        .unwrap();
    let paths = tree["paths"].as_array().unwrap();
    for path in ["src/fn.ts", "saved.temp.ts"] {
        assert!(paths.contains(&json!(path)));
    }
    for path in [
        "src/hidden.ts",
        "src/unsafe.ts",
        "src/summary.ts",
        "private/notes.md",
        "app.temp.ts",
        "src/tmp/hello.rs",
    ] {
        assert!(!paths.contains(&json!(path)));
        assert!(
            p.rpc(
                "ws.agentRead",
                json!({"path":path,"allowMissing":true,"ignore":["src/summary.ts"]})
            )
            .is_err(),
            "{path}"
        );
    }
    assert!(p
        .rpc(
            "ws.agentRead",
            json!({"path":"../lost.ts","allowMissing":true})
        )
        .is_err());
    let missing = p
        .rpc(
            "ws.agentRead",
            json!({"path":"src/new/file.ts","allowMissing":true}),
        )
        .unwrap();
    assert_eq!(missing, json!({"missing":true}));
    let hit = p
        .rpc("ws.agentSearch", json!({"query":"calculateRate"}))
        .unwrap();
    assert_eq!(hit["files"][0]["path"], "src/fn.ts");
    let fragment = p
        .rpc(
            "ws.agentRead",
            json!({"path":"src/fn.ts","startLine":2,"endLine":3}),
        )
        .unwrap();
    assert_eq!(fragment["startLine"], 2);
    assert_eq!(fragment["endLine"], 3);
    assert_eq!(
        fragment["text"],
        "export function calculateRate() {\n  return 42;\n"
    );
    assert_eq!(fragment["partial"], true);
    fs::write(p.root.join(".gitignore"), "src/\n").unwrap();
    assert!(!p
        .rpc("ws.agentTree", json!({}))
        .unwrap()
        .to_string()
        .contains("src/"));
}

#[test]
fn group_review_requires_all_versions_and_preserves_external_edits() {
    let p = TestProject::new();
    fs::write(p.root.join("a.ts"), "before").unwrap();
    fs::write(p.root.join("remove.md"), "keep").unwrap();
    let mut group = json!({"confirmed":true,"changes":[
        {"path":"a.ts","original":"before","updated":"changed"},
        {"path":"b.ts","original":null,"updated":"created"},
        {"path":"remove.md","original":"keep","updated":null}
    ]});
    assert!(p.rpc("ws.applyGroup", group.clone()).is_err());
    group["deleteConfirmed"] = true.into();
    fs::write(p.root.join("remove.md"), "external").unwrap();
    assert!(p.rpc("ws.applyGroup", group.clone()).is_err());
    assert_eq!(fs::read_to_string(p.root.join("a.ts")).unwrap(), "before");
    assert_eq!(p.rpc("ws.checkpoints", json!({})).unwrap(), json!([]));
    fs::write(p.root.join("remove.md"), "keep").unwrap();
    let id = p.rpc("ws.applyGroup", group).unwrap()["id"].clone();
    assert_eq!(
        p.rpc("ws.checkpoints", json!({})).unwrap()[0]["paths"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let inspect = p.rpc("ws.inspectGroup", json!({"id":id})).unwrap();
    assert_eq!(inspect["changes"][0]["updated"], "keep");
    let mut undo = json!({"id":id,"confirmed":true});
    assert!(p.rpc("ws.undoGroup", undo.clone()).is_err());
    undo["deleteConfirmed"] = true.into();
    fs::write(p.root.join("a.ts"), "external").unwrap();
    assert!(p.rpc("ws.undoGroup", undo.clone()).is_err());
    assert_eq!(fs::read_to_string(p.root.join("a.ts")).unwrap(), "external");
    assert!(p.root.join("b.ts").exists() && !p.root.join("remove.md").exists());
    fs::write(p.root.join("a.ts"), "changed").unwrap();
    p.rpc("ws.undoGroup", undo.clone()).unwrap();
    assert_eq!(fs::read_to_string(p.root.join("a.ts")).unwrap(), "before");
    assert!(!p.root.join("b.ts").exists() && p.root.join("remove.md").exists());
    assert!(p.rpc("ws.undoGroup", undo).is_err());
    assert_eq!(
        p.rpc("ws.checkpoints", json!({})).unwrap()[0]["status"],
        "undone"
    );
    for name in [".env", "../bad.ts", "ignored.ts", "project.pem"] {
        assert!(p
            .rpc(
                "ws.applyGroup",
                json!({"confirmed":true,"ignore":["ignored.ts"],"changes":[
                    {"path":name,"original":null,"updated":"data"}
                ]})
            )
            .is_err());
    }
}

#[test]
fn incomplete_checkpoint_reconciles_without_replaying_writes() {
    let p = TestProject::new();
    p.rpc("ws.checkpoints", json!({})).unwrap();
    let db = action_db(&p.fixture.join("journal.sqlite")).unwrap();
    db.execute(
        "INSERT INTO checkpoints(id,root,status) VALUES (10,?1,'pending')",
        [p.root.to_str().unwrap()],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO checkpoint_files VALUES (10,'first.ts',NULL,'first','writing');
        INSERT INTO checkpoint_files VALUES (10,'second.ts',NULL,'second','before');",
    )
    .unwrap();
    drop(db);
    fs::write(p.root.join("first.ts"), "first").unwrap();
    fs::write(p.root.join("second.ts"), "external").unwrap();
    let log = p.rpc("ws.checkpoints", json!({})).unwrap();
    assert_eq!(log[0]["status"], "partial");
    p.rpc(
        "ws.undoGroup",
        json!({"id":10,"confirmed":true,"deleteConfirmed":true}),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(p.root.join("second.ts")).unwrap(),
        "external"
    );
    assert!(!p.root.join("first.ts").exists());
}

#[test]
fn agent_tests_run_in_a_copy_then_rollback_group() {
    let _serial = TEST_RUN.lock().unwrap_or_else(|e| e.into_inner());
    let p = TestProject::new();
    fs::write(p.root.join(".env"), "PRIVATE=1").unwrap();
    fs::write(p.root.join("test-only.js"), "module.exports=2").unwrap();
    let test="const fs = require('node:fs');\nconst assert = require('node:assert');\nfs.writeFileSync('generated.txt','temp');\nassert.ok(!fs.existsSync('.env'));\nassert.equal(require('./test-only.js'),4);\n";
    fs::write(p.root.join("calc.test.cjs"), test).unwrap();
    let run = |command: &str| {
        dispatch(
            &p.root,
            &p.fixture.join("journal.sqlite"),
            "ws.run",
            &json!({"agent":true,"command":command,"confirmed":true,"id":"copy","timeoutMs":10000}),
            false,
            |_| {},
        )
    };
    let failure = run("node --test").unwrap();
    assert_eq!(failure["ok"], false);
    assert!(failure["output"]
        .as_str()
        .unwrap()
        .contains("calc.test.cjs"));
    assert!(!p.root.join("generated.txt").exists());
    let group = p
        .rpc(
            "ws.applyGroup",
            json!({"confirmed":true,"changes":[
                {"path":"test-only.js","original":"module.exports=2","updated":"module.exports=4"},
                {"path":"result.md","original":null,"updated":"done"}
            ]}),
        )
        .unwrap();
    let passed = run("node --test").unwrap();
    assert_eq!(passed["ok"], true, "{passed}");
    assert!(!p.root.join("generated.txt").exists());
    p.rpc(
        "ws.undoGroup",
        json!({"id":group["id"],"confirmed":true,"deleteConfirmed":true}),
    )
    .unwrap();
    assert!(!p.root.join("result.md").exists());
    assert_eq!(
        fs::read_to_string(p.root.join("test-only.js")).unwrap(),
        "module.exports=2"
    );
    assert!(run("npm install").is_err());
    let outside = p.fixture.join("linked.cjs");
    fs::write(&outside, "x").unwrap();
    fs::hard_link(&outside, p.root.join("linked.cjs")).unwrap();
    assert!(run("node --test").is_err());
}

#[test]
fn git_status_is_local_read_only_and_ignores_repository_commands() {
    let p = TestProject::new();
    assert_eq!(p.rpc("ws.git", json!({})).unwrap()["repository"], false);
    fs::create_dir_all(p.root.join(".git/objects")).unwrap();
    fs::create_dir_all(p.root.join(".git/refs/heads")).unwrap();
    fs::write(p.root.join(".git/HEAD"), "ref: refs/heads/test\n").unwrap();
    fs::write(p.root.join(".git/config"),"[core]\nfsmonitor = nonexisting-program\n[filter \"custom\"]\nclean = nonexisting-program\nrequired = true\n").unwrap();
    fs::write(p.root.join("file.rs"), "fn main(){}").unwrap();
    let data = p.rpc("ws.git", json!({})).unwrap();
    assert_eq!(data["branch"], "test");
    assert!(
        data["status"].as_str().unwrap().contains("file.rs"),
        "{data}"
    );
    assert!(!p.root.join(".git/index").exists() && !p.root.join(".git/index.lock").exists());
    assert_eq!(
        fs::read_to_string(p.root.join(".git/HEAD")).unwrap(),
        "ref: refs/heads/test\n"
    );
}

#[test]
fn nested_and_inline_credentials_are_never_sent_to_the_agent() {
    let p = TestProject::new();
    for (i, contents) in [
        r#"{"host":"localhost","db":{"password":"example"}}"#,
        r#"{"x":0,"auth":{"clientSecret":"private"}}"#,
        "Visit https://alice:example@example.invalid/path",
        "See sk-00000000000000000000",
        "const k = 'hf_00000000000000000000'",
        "const k = 'AIza00000000000000000000'",
    ]
    .iter()
    .enumerate()
    {
        let path = format!("sample{i}.ts");
        fs::write(p.root.join(&path), contents).unwrap();
        assert!(
            p.rpc("ws.agentRead", json!({"path":path,"allowMissing":true}))
                .is_err(),
            "{i}"
        );
        assert!(p
            .rpc(
                "ws.applyGroup",
                json!({"confirmed":true,"changes":[
                    {"path":path,"original":contents,"updated":"replace"}
                ]})
            )
            .is_err());
    }
    let data = p.rpc("ws.agentTree", json!({})).unwrap();
    assert_eq!(data["paths"], json!([]));
}

#[test]
#[ignore = "Optional read-only integration check on the source checkout"]
fn inspect_local_worktree_without_touching_index() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let folder = files::canonical_root(root.to_str().unwrap()).unwrap();
    let index = folder.join(".git/index");
    let before = fs::read(&index).unwrap();
    let last_write = fs::metadata(&index).unwrap().modified().unwrap();
    let data = git::inspect(&folder).unwrap();
    assert_eq!(data["repository"], true);
    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(
        fs::metadata(&index).unwrap().modified().unwrap(),
        last_write
    );
    let status = data["status"].as_str().unwrap();
    let diff = data["diff"].as_str().unwrap();
    println!(
        "Read-only Git. Status {} bytes, local diff {} bytes",
        status.len(),
        diff.len()
    );
    if status
        .lines()
        .any(|line| line.starts_with(" M ") || line.starts_with("M  "))
    {
        assert!(diff.contains("diff --git "));
    }
}

#[test]
fn approved_cargo_build_uses_rustup_proxy_in_a_temporary_copy() {
    let _serial = TEST_RUN.lock().unwrap_or_else(|e| e.into_inner());
    let p = TestProject::new();
    fs::write(p.root.join("Cargo.toml"),"[package]\nname=\"example\"\nversion=\"0.0.1\"\nedition=\"2021\"\n[lib]\npath=\"calc.rs\"\n").unwrap();
    let build = || {
        dispatch(
            &p.root,
            &p.fixture.join("journal.sqlite"),
            "ws.run",
            &json!({"agent":true,"command":"cargo build --offline","confirmed":true,"id":"cargo","timeoutMs":30000}),
            false,
            |_| {},
        )
    };
    fs::write(p.root.join("calc.rs"), "pub const RESULT:u32=(;\n").unwrap();
    let failure = build().unwrap();
    assert_eq!(failure["ok"], false);
    assert!(
        failure["output"].as_str().unwrap().contains("calc.rs"),
        "{failure}"
    );
    fs::write(p.root.join("calc.rs"), "pub const RESULT:u32=2;\n").unwrap();
    let success = build().unwrap();
    assert_eq!(success["ok"], true, "{success}");
    assert!(!p.root.join("target").exists());
    assert!(!p.root.join("Cargo.lock").exists());
}
