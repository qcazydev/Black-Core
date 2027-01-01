// Start a separately built Windows binary on a fresh isolated 1.0.7 database.
// Usage: node tests/migration110.mjs .local/migration110.exe
import assert from "node:assert/strict";
import { readFile, mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as wait } from "node:timers/promises";
import { launch, errors } from "./window.mjs";

const identifier = process.argv[3] || "dev.qcazy.blackcore.migration110";
assert.match(identifier, /^dev\.qcazy\.blackcore\.migration110[a-z0-9-]*$/);
const exe = path.resolve(process.argv[2]);
assert.ok(
  (await readFile(exe)).includes(Buffer.from(identifier)),
  "Build with TAURI_CONFIG.identifier=" + identifier,
);
const profile = path.join(process.env.LOCALAPPDATA, identifier);
const root = path.join(profile, "Старый проект");
const file = path.join(profile, "black-core.sqlite3");
const marker = path.join(root, "заметки.txt");
const model = path.join(profile, "manual", "old-instruct.gguf");
const modelName = "old-instruct";
const folders = { dirs: [path.join(profile, "linked")] };
const at = Date.now() - 4000;
const config = {
  provider: "builtin",
  baseUrl: "",
  model: modelName,
  context: 32768,
  maxTokens: 6192,
  limitReasoning: true,
  topP: 0.87,
  temperature: 0.24,
};
const project = {
  id: "p107",
  name: "Старый проект",
  root,
  instructions: "Пиши по-русски.",
  autoContext: false,
};
const chat = {
  id: "c107",
  title: "Прежняя переписка",
  at,
  project: project.id,
  draft: "Черновик 1.0.7",
  files: [],
  messages: [
    {
      id: "m1",
      role: "user",
      at: at - 100,
      content: "Что было в прошлой версии?",
    },
    {
      id: "m2",
      role: "assistant",
      model: modelName,
      provider: "builtin",
      at,
      content: "Сообщение из версии 1.0.7",
    },
  ],
};
const run = {
  id: "r107",
  provider: "builtin",
  at,
  model: modelName,
  cancelled: false,
  stats: { inputTokens: 32, outputTokens: 24, tps: 10 },
};
const main = {
  provider: "builtin",
  current: chat.id,
  active: model,
  configs: {
    builtin: config,
    compatible: {
      provider: "compatible",
      model: "old-chat",
      baseUrl: "http://127.0.0.1:8088/v1",
      context: 16384,
      maxTokens: 4150,
    },
  },
  profiles: {
    [model]: { backend: "mixed", threads: 6, layers: 7, context: 32768 },
  },
  generations: { [model]: config },
  hidden: [path.join(profile, "hidden.gguf")],
  local: [
    {
      path: model,
      name: modelName,
      size: 12345678,
      estimate: 682532489,
      totalLayers: 17,
      contextMax: 32768,
    },
  ],
  panel: false,
  size: 17,
  autoLoad: false,
  themeCompact: true,
};
const sample = { at, cpu: 12, ramUsed: 1342177280 };
const note = "Файл старого проекта";
const seed = [
  ["settings", "main", main],
  ["settings", "modelFolders", folders],
  ["chat", chat.id, chat],
  ["project", project.id, project],
  ["run", run.id, run],
  ["offline", "main", true],
];
// Refuse to overwrite any existing profile, even a previous test run.
await mkdir(profile);
await mkdir(root);
await mkdir(folders.dirs[0]);
await writeFile(marker, note, { flag: "wx" });
{
  const db = new DatabaseSync(file);
  try {
    // Schema and document structure from Black Core 1.0.7 (1fabc25).
    db.exec(
      "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; BEGIN IMMEDIATE; " +
        "CREATE TABLE docs (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind,id)); " +
        "CREATE TABLE roots (path TEXT PRIMARY KEY NOT NULL); CREATE TABLE samples (at INTEGER PRIMARY KEY, value TEXT NOT NULL); PRAGMA user_version=1;",
    );
    const put = db.prepare("INSERT INTO docs VALUES(?,?,?)");
    for (const [kind, id, doc] of seed) put.run(kind, id, JSON.stringify(doc));
    db.prepare("INSERT INTO roots VALUES(?)").run(root);
    db.prepare("INSERT INTO samples VALUES(?,?)").run(
      at,
      JSON.stringify(sample),
    );
    db.exec("COMMIT");
  } finally {
    db.close();
  }
}

function verify(snapshot, size) {
  assert.equal(snapshot.offline, true);
  assert.deepEqual(snapshot.chat[chat.id], chat);
  assert.deepEqual(snapshot.project[project.id], project);
  assert.deepEqual(snapshot.run[run.id], run);
  assert.deepEqual(snapshot.settings.modelFolders, folders);
  const saved = snapshot.settings.main;
  for (const [key, value] of Object.entries({ ...main, size })) {
    if (key === "configs") {
      for (const [name, cfg] of Object.entries(value))
        assert.deepEqual(saved.configs[name], cfg);
    } else assert.deepEqual(saved[key], value, key);
  }
}
function verifyDefaults(prefs) {
  assert.equal(prefs.idleMinutes, 0);
  assert.equal(prefs.notifications, true);
  assert.deepEqual(prefs.agentLimits, {
    steps: 12,
    minutes: 12,
    tokens: 12000,
  });
  assert.deepEqual(prefs.presets, {});
  assert.ok(prefs.configs.ollama);
}

for (const first of [true, false]) {
  const app = await launch(exe);
  try {
    const { page, rpc } = app;
    await page.locator(".sidebar").waitFor();
    assert.equal(
      path.dirname((await rpc("engine.scan")).dir).toLowerCase(),
      profile.toLowerCase(),
    );
    await page
      .getByText("Сообщение из версии 1.0.7", { exact: true })
      .first()
      .waitFor();
    assert.equal(
      await page.locator("textarea").first().inputValue(),
      chat.draft,
    );
    const old = await rpc("db.read");
    verify(old, first ? 17 : 18);
    if (first) {
      await page
        .locator(".sidebar")
        .getByText("Настройки", { exact: false })
        .last()
        .click();
      const size = page.getByLabel("Размер текста диалога");
      assert.equal(await size.inputValue(), "17");
      assert.equal(
        await page.getByLabel("Компактный диалог").isChecked(),
        true,
      );
      await size.selectOption("18");
      for (let i = 0; i < 80; i++) {
        if ((await rpc("db.read")).settings.main.size === 18) break;
        await wait(100);
      }
    }
    const saved = await rpc("db.read");
    verify(saved, 18);
    verifyDefaults(saved.settings.main);
    assert.ok(
      (await rpc("db.samples", { limit: 500 })).some(
        (s) => s.at === sample.at && s.cpu === sample.cpu,
      ),
    );
    assert.equal(await readFile(marker, "utf8"), note);
  } finally {
    await app.close();
  }
}
const check = new DatabaseSync(file, { readOnly: true });
try {
  assert.equal(
    check.prepare("PRAGMA integrity_check").get().integrity_check,
    "ok",
  );
  assert.equal(check.prepare("SELECT path FROM roots").get().path, root);
  assert.equal(check.prepare("PRAGMA user_version").get().user_version, 1);
} finally {
  check.close();
}
assert.deepEqual(errors, []);
console.log(
  "PASS. SQLite 1.0.7 to 1.1.0, chat, draft, project, model settings, provider, usage, defaults, write and restart.",
);
