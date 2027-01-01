use super::*;
use std::{cell::RefCell, fs};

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
        json!([{"path":"main.py","text":"hello","partial":false}])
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
